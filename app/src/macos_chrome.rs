//! macOS 26 (Tahoe) window chrome integration for Blood Notes.
//!
//! On macOS 26, AppKit (`NSThemeFrame`) selects a window's corner radius contextually:
//! - Standard titled windows without a visible toolbar receive a 16pt corner radius.
//! - Windows with a visible unified `NSToolbar` (`NSWindowToolbarStyleUnified`) — like Apple Notes,
//!   Finder, and Safari — receive the 26pt continuous corner radius.
//!
//! Because Rune's custom `Titlebar` creates a full-size-content `NSWindow` without an `NSToolbar`,
//! this module attaches an empty, separator-free unified `NSToolbar` on macOS when the native window
//! is created, and installs a pass-through `hitTest:` hook on `NSTitlebarView` so the empty toolbar
//! never intercepts clicks or cursor hit-testing intended for Blood Notes' header buttons while
//! keeping native traffic-light buttons, native window tabs, and full-screen behavior intact.
//!
//! In full screen AppKit keeps a window's toolbar on screen as an opaque band over the top of the
//! content, so the toolbar is taken off before the window enters and put back once it has left.

use rune::WindowHandle;

#[cfg(not(target_os = "macos"))]
pub fn configure_window(_window: &WindowHandle) {}

#[cfg(not(target_os = "macos"))]
pub fn release_window(_window: &WindowHandle) {}

#[cfg(target_os = "macos")]
pub use imp::{configure_window, release_window};

#[cfg(target_os = "macos")]
mod imp {
    use rune::WindowHandle;
    use rune::raw_window_handle::RawWindowHandle;
    use std::collections::{HashMap, HashSet};
    use std::ffi::{CStr, c_char, c_void};
    use std::ptr;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock};

    // Objective-C `BOOL` matches `__OBJC_BOOL_IS_BOOL`: `bool` on ARM64, `i8` on x86_64.
    #[cfg(target_arch = "aarch64")]
    type ObjcBool = bool;
    #[cfg(target_arch = "aarch64")]
    const OBJC_YES: ObjcBool = true;
    #[cfg(target_arch = "aarch64")]
    const OBJC_NO: ObjcBool = false;

    #[cfg(not(target_arch = "aarch64"))]
    type ObjcBool = i8;
    #[cfg(not(target_arch = "aarch64"))]
    const OBJC_YES: ObjcBool = 1;
    #[cfg(not(target_arch = "aarch64"))]
    const OBJC_NO: ObjcBool = 0;

    #[inline]
    fn from_objc_bool(v: ObjcBool) -> bool {
        #[cfg(target_arch = "aarch64")]
        {
            v
        }
        #[cfg(not(target_arch = "aarch64"))]
        {
            v != 0
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSPoint {
        x: f64,
        y: f64,
    }

    const NS_WINDOW_TOOLBAR_STYLE_UNIFIED: isize = 3;
    const NS_TITLEBAR_SEPARATOR_STYLE_NONE: isize = 1;
    const NS_TOOLBAR_DISPLAY_MODE_ICON_ONLY: usize = 2;
    const NS_WINDOW_STYLE_MASK_FULL_SCREEN: usize = 1 << 14;
    const NS_WINDOW_CLOSE_BUTTON: usize = 0;
    const NS_WINDOW_MINIATURIZE_BUTTON: usize = 1;
    const NS_WINDOW_ZOOM_BUTTON: usize = 2;

    #[link(name = "objc", kind = "dylib")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn object_getClass(obj: *const c_void) -> *mut c_void;
        fn class_getSuperclass(cls: *const c_void) -> *mut c_void;
        fn class_getName(cls: *const c_void) -> *const c_char;
        fn class_getInstanceMethod(cls: *const c_void, sel: *mut c_void) -> *mut c_void;
        fn method_getImplementation(method: *const c_void) -> *const c_void;
        fn method_getTypeEncoding(method: *const c_void) -> *const c_char;
        fn method_setImplementation(method: *mut c_void, imp: *const c_void) -> *const c_void;
        fn class_addMethod(
            cls: *mut c_void,
            sel: *mut c_void,
            imp: *const c_void,
            types: *const c_char,
        ) -> ObjcBool;
        fn objc_allocateClassPair(
            superclass: *mut c_void,
            name: *const c_char,
            extra_bytes: usize,
        ) -> *mut c_void;
        fn objc_registerClassPair(cls: *mut c_void);
        fn objc_msgSend();
    }

    /// Lock-free fast path for the primary Blood Notes `NSWindow` pointer.
    static PRIMARY_WINDOW: AtomicUsize = AtomicUsize::new(0);
    /// Complete set of live Blood Notes `NSWindow` pointers configured with our empty toolbar.
    static REGISTERED_WINDOWS: Mutex<Option<HashSet<usize>>> = Mutex::new(None);

    /// Lock-free fast path for `NSTitlebarView`'s own class and original `-hitTest:` IMP.
    static FAST_TITLEBAR_CLASS: AtomicUsize = AtomicUsize::new(0);
    static FAST_ORIG_HIT_TEST: AtomicUsize = AtomicUsize::new(0);
    /// Fallback map (`own_class -> original hitTest: IMP`) if multiple titlebar view classes exist.
    static HOOKED_HIT_TEST: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);

    type HitTestImp = unsafe extern "C" fn(*mut c_void, *mut c_void, NSPoint) -> *mut c_void;

    #[inline]
    unsafe fn sel(name: &'static CStr) -> *mut c_void {
        unsafe { sel_registerName(name.as_ptr()) }
    }

    #[inline]
    unsafe fn msg_ptr0(obj: *mut c_void, s: *mut c_void) -> *mut c_void {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s) }
    }

    #[inline]
    unsafe fn msg_ptr1(obj: *mut c_void, s: *mut c_void, a1: *mut c_void) -> *mut c_void {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, a1) }
    }

    #[inline]
    unsafe fn msg_ptr_cstr(obj: *mut c_void, s: *mut c_void, a1: *const c_char) -> *mut c_void {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_char) -> *mut c_void =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, a1) }
    }

    #[inline]
    unsafe fn msg_ptr_usize(obj: *mut c_void, s: *mut c_void, a1: usize) -> *mut c_void {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> *mut c_void =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, a1) }
    }

    #[inline]
    unsafe fn msg_usize0(obj: *mut c_void, s: *mut c_void) -> usize {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void) -> usize =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s) }
    }

    #[inline]
    unsafe fn msg_bool_ptr(obj: *mut c_void, s: *mut c_void, a1: *mut c_void) -> bool {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> ObjcBool =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        from_objc_bool(unsafe { f(obj, s, a1) })
    }

    #[inline]
    unsafe fn msg_void0(obj: *mut c_void, s: *mut c_void) {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void) =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s) };
    }

    #[inline]
    unsafe fn msg_void_ptr(obj: *mut c_void, s: *mut c_void, a1: *mut c_void) {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, a1) };
    }

    #[inline]
    unsafe fn msg_void_bool(obj: *mut c_void, s: *mut c_void, a1: ObjcBool) {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void, ObjcBool) =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, a1) };
    }

    #[inline]
    unsafe fn msg_void_isize(obj: *mut c_void, s: *mut c_void, a1: isize) {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void, isize) =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, a1) };
    }

    #[inline]
    unsafe fn msg_void_usize(obj: *mut c_void, s: *mut c_void, a1: usize) {
        let f: unsafe extern "C" fn(*mut c_void, *mut c_void, usize) =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, a1) };
    }

    #[inline]
    unsafe fn msg_void_ptr3(
        obj: *mut c_void,
        s: *mut c_void,
        a1: *mut c_void,
        a2: *mut c_void,
        a3: *mut c_void,
    ) {
        let f: unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            *mut c_void,
            *mut c_void,
            *mut c_void,
        ) = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, a1, a2, a3) };
    }

    #[inline]
    unsafe fn msg_void_ptr4(
        obj: *mut c_void,
        s: *mut c_void,
        a1: *mut c_void,
        a2: *mut c_void,
        a3: *mut c_void,
        a4: *mut c_void,
    ) {
        let f: unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            *mut c_void,
            *mut c_void,
            *mut c_void,
            *mut c_void,
        ) = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, s, a1, a2, a3, a4) };
    }

    unsafe fn ns_string(text: &CStr) -> *mut c_void {
        let cls = unsafe { objc_getClass(c"NSString".as_ptr()) };
        if cls.is_null() {
            return ptr::null_mut();
        }
        unsafe { msg_ptr_cstr(cls, sel(c"stringWithUTF8String:"), text.as_ptr()) }
    }

    #[inline]
    unsafe fn responds_to(obj: *mut c_void, target_sel: *mut c_void) -> bool {
        unsafe { msg_bool_ptr(obj, sel(c"respondsToSelector:"), target_sel) }
    }

    /// Returns the object's real class below any `NSKVONotifying_` KVO subclass.
    unsafe fn own_class(obj: *mut c_void) -> *mut c_void {
        let mut cls = unsafe { object_getClass(obj) };
        while !cls.is_null() {
            let name_ptr = unsafe { class_getName(cls) };
            if name_ptr.is_null() {
                break;
            }
            let bytes = unsafe { CStr::from_ptr(name_ptr) }.to_bytes();
            if !bytes.starts_with(b"NSKVONotifying_") {
                return cls;
            }
            cls = unsafe { class_getSuperclass(cls) };
        }
        ptr::null_mut()
    }

    fn is_registered_window(win: *mut c_void) -> bool {
        let addr = win as usize;
        if addr == 0 {
            return false;
        }
        if PRIMARY_WINDOW.load(Ordering::Acquire) == addr {
            return true;
        }
        let guard = REGISTERED_WINDOWS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.as_ref().is_some_and(|set| set.contains(&addr))
    }

    fn register_window(win: *mut c_void) {
        let addr = win as usize;
        if addr == 0 {
            return;
        }
        let _ = PRIMARY_WINDOW.compare_exchange(0, addr, Ordering::AcqRel, Ordering::Acquire);
        let mut guard = REGISTERED_WINDOWS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.get_or_insert_with(HashSet::new).insert(addr);
    }

    fn unregister_window(win: *mut c_void) {
        let addr = win as usize;
        if addr == 0 {
            return;
        }
        let _ = PRIMARY_WINDOW.compare_exchange(addr, 0, Ordering::AcqRel, Ordering::Acquire);
        let mut guard = REGISTERED_WINDOWS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(set) = guard.as_mut() {
            set.remove(&addr);
            if PRIMARY_WINDOW.load(Ordering::Acquire) == 0
                && let Some(&next) = set.iter().next()
            {
                let _ =
                    PRIMARY_WINDOW.compare_exchange(0, next, Ordering::AcqRel, Ordering::Acquire);
            }
        }
    }

    unsafe fn lookup_orig_hit_test(this: *mut c_void) -> Option<HitTestImp> {
        let cls = unsafe { own_class(this) };
        if cls.is_null() {
            return None;
        }
        let key = cls as usize;
        if FAST_TITLEBAR_CLASS.load(Ordering::Acquire) == key {
            let imp = FAST_ORIG_HIT_TEST.load(Ordering::Acquire);
            if imp != 0 {
                return Some(unsafe { std::mem::transmute::<usize, HitTestImp>(imp) });
            }
        }
        let imp = {
            let guard = HOOKED_HIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
            guard.as_ref().and_then(|map| map.get(&key).copied())
        }?;
        if imp == 0 {
            return None;
        }
        Some(unsafe { std::mem::transmute::<usize, HitTestImp>(imp) })
    }

    /// Pass-through `-hitTest:` hook on `NSTitlebarView` for Blood Notes windows:
    /// lets native traffic-light buttons work normally while letting empty unified-toolbar space
    /// fall through to Rune's content view for header buttons, cursor updates, and `.window_drag()`.
    unsafe extern "C" fn titlebar_hit_test(
        this: *mut c_void,
        cmd: *mut c_void,
        point: NSPoint,
    ) -> *mut c_void {
        if this.is_null() {
            return ptr::null_mut();
        }
        let Some(orig) = (unsafe { lookup_orig_hit_test(this) }) else {
            return ptr::null_mut();
        };
        let hit = unsafe { orig(this, cmd, point) };
        if hit.is_null() {
            return ptr::null_mut();
        }
        let win = unsafe { msg_ptr0(this, sel(c"window")) };
        if win.is_null() || !is_registered_window(win) {
            return hit;
        }
        let mask = unsafe { msg_usize0(win, sel(c"styleMask")) };
        if (mask & NS_WINDOW_STYLE_MASK_FULL_SCREEN) != 0 {
            return hit;
        }
        let std_btn_sel = unsafe { sel(c"standardWindowButton:") };
        let desc_sel = unsafe { sel(c"isDescendantOf:") };
        for kind in [
            NS_WINDOW_CLOSE_BUTTON,
            NS_WINDOW_MINIATURIZE_BUTTON,
            NS_WINDOW_ZOOM_BUTTON,
        ] {
            let btn = unsafe { msg_ptr_usize(win, std_btn_sel, kind) };
            if !btn.is_null() && (hit == btn || unsafe { msg_bool_ptr(hit, desc_sel, btn) }) {
                return hit;
            }
        }
        ptr::null_mut()
    }

    unsafe fn install_titlebar_hit_test_hook(ns_window: *mut c_void) {
        let close = unsafe {
            msg_ptr_usize(
                ns_window,
                sel(c"standardWindowButton:"),
                NS_WINDOW_CLOSE_BUTTON,
            )
        };
        if close.is_null() {
            return;
        }
        let titlebar_view = unsafe { msg_ptr0(close, sel(c"superview")) };
        if titlebar_view.is_null() {
            return;
        }
        let cls = unsafe { own_class(titlebar_view) };
        if cls.is_null() {
            return;
        }
        let key = cls as usize;
        let mut guard = HOOKED_HIT_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let map = guard.get_or_insert_with(HashMap::new);
        if map.contains_key(&key) {
            return;
        }
        let hit_sel = unsafe { sel(c"hitTest:") };
        let method = unsafe { class_getInstanceMethod(cls, hit_sel) };
        if method.is_null() {
            return;
        }
        let parent = unsafe { class_getSuperclass(cls) };
        let parent_method = if parent.is_null() {
            ptr::null_mut()
        } else {
            unsafe { class_getInstanceMethod(parent, hit_sel) }
        };
        let orig = unsafe { method_getImplementation(method) } as usize;
        let hook_fn: HitTestImp = titlebar_hit_test;
        let hook_ptr = hook_fn as *const () as *const c_void;
        if orig == 0 || orig == hook_ptr as usize {
            return;
        }
        map.insert(key, orig);
        if FAST_TITLEBAR_CLASS.load(Ordering::Acquire) == 0 {
            FAST_ORIG_HIT_TEST.store(orig, Ordering::Release);
            FAST_TITLEBAR_CLASS.store(key, Ordering::Release);
        }
        if method != parent_method {
            let prev = unsafe { method_setImplementation(method, hook_ptr) } as usize;
            if prev != 0 && prev != orig {
                map.insert(key, prev);
                if FAST_TITLEBAR_CLASS.load(Ordering::Acquire) == key {
                    FAST_ORIG_HIT_TEST.store(prev, Ordering::Release);
                }
            }
        } else {
            let types = unsafe { method_getTypeEncoding(method) };
            let added = unsafe { class_addMethod(cls, hit_sel, hook_ptr, types) };
            if !from_objc_bool(added) {
                map.remove(&key);
                if FAST_TITLEBAR_CLASS.load(Ordering::Acquire) == key {
                    FAST_TITLEBAR_CLASS.store(0, Ordering::Release);
                    FAST_ORIG_HIT_TEST.store(0, Ordering::Release);
                }
            }
        }
    }

    fn with_ns_window(window: &WindowHandle, f: impl FnOnce(*mut c_void)) {
        let _ = window.with_raw_handle(|h| {
            if let RawWindowHandle::AppKit(appkit) = h.as_raw() {
                let ns_window = unsafe { msg_ptr0(appkit.ns_view.as_ptr(), sel(c"window")) };
                if !ns_window.is_null() {
                    f(ns_window);
                }
            }
        });
    }

    /// Gives the window an empty, invisible `NSToolbar` unless it already has a toolbar.
    unsafe fn attach_toolbar(ns_window: *mut c_void) {
        unsafe {
            if !msg_ptr0(ns_window, sel(c"toolbar")).is_null() {
                return;
            }
            let toolbar_cls = objc_getClass(c"NSToolbar".as_ptr());
            let ident = ns_string(c"dev.bloodnotes.toolbar");
            if toolbar_cls.is_null() || ident.is_null() {
                return;
            }
            let alloc = msg_ptr0(toolbar_cls, sel(c"alloc"));
            if alloc.is_null() {
                return;
            }
            let toolbar = msg_ptr1(alloc, sel(c"initWithIdentifier:"), ident);
            if toolbar.is_null() {
                return;
            }
            msg_void_bool(toolbar, sel(c"setAllowsUserCustomization:"), OBJC_NO);
            msg_void_bool(toolbar, sel(c"setAutosavesConfiguration:"), OBJC_NO);
            msg_void_usize(
                toolbar,
                sel(c"setDisplayMode:"),
                NS_TOOLBAR_DISPLAY_MODE_ICON_ONLY,
            );
            msg_void_bool(toolbar, sel(c"setVisible:"), OBJC_YES);
            let baseline_sel = sel(c"setShowsBaselineSeparator:");
            if responds_to(toolbar, baseline_sel) {
                msg_void_bool(toolbar, baseline_sel, OBJC_NO);
            }
            msg_void_ptr(ns_window, sel(c"setToolbar:"), toolbar);
            msg_void0(toolbar, sel(c"release"));
        }
    }

    /// The registered Blood Notes window a notification is about.
    unsafe fn notified_window(notification: *mut c_void) -> Option<*mut c_void> {
        if notification.is_null() {
            return None;
        }
        let win = unsafe { msg_ptr0(notification, sel(c"object")) };
        is_registered_window(win).then_some(win)
    }

    /// Takes the toolbar off before the transition starts, so AppKit never builds the band.
    unsafe extern "C" fn will_enter_full_screen(
        _this: *mut c_void,
        _cmd: *mut c_void,
        notification: *mut c_void,
    ) {
        if let Some(win) = unsafe { notified_window(notification) } {
            unsafe { msg_void_ptr(win, sel(c"setToolbar:"), ptr::null_mut()) };
        }
    }

    /// Puts the toolbar back only after the transition ends: any earlier and the band shows, and
    /// the traffic lights jump, while the window animates back.
    unsafe extern "C" fn did_exit_full_screen(
        _this: *mut c_void,
        _cmd: *mut c_void,
        notification: *mut c_void,
    ) {
        if let Some(win) = unsafe { notified_window(notification) } {
            unsafe { attach_toolbar(win) };
        }
    }

    /// The one object that hears every window's full-screen notifications. It is never released.
    fn full_screen_observer() -> *mut c_void {
        static OBSERVER: OnceLock<usize> = OnceLock::new();
        *OBSERVER.get_or_init(|| unsafe {
            let ns_object = objc_getClass(c"NSObject".as_ptr());
            if ns_object.is_null() {
                return 0;
            }
            let cls =
                objc_allocateClassPair(ns_object, c"BloodNotesFullScreenObserver".as_ptr(), 0);
            if cls.is_null() {
                return 0;
            }
            type NotificationImp = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void);
            let methods: [(&'static CStr, NotificationImp); 2] = [
                (c"willEnterFullScreen:", will_enter_full_screen),
                (c"didExitFullScreen:", did_exit_full_screen),
            ];
            for (name, imp) in methods {
                class_addMethod(
                    cls,
                    sel(name),
                    imp as *const () as *const c_void,
                    c"v@:@".as_ptr(),
                );
            }
            objc_registerClassPair(cls);
            msg_ptr0(cls, sel(c"new")) as usize
        }) as *mut c_void
    }

    unsafe fn notification_center() -> *mut c_void {
        let cls = unsafe { objc_getClass(c"NSNotificationCenter".as_ptr()) };
        if cls.is_null() {
            return ptr::null_mut();
        }
        unsafe { msg_ptr0(cls, sel(c"defaultCenter")) }
    }

    unsafe fn stop_observing_full_screen(ns_window: *mut c_void) {
        let (center, observer) = (unsafe { notification_center() }, full_screen_observer());
        if center.is_null() || observer.is_null() {
            return;
        }
        unsafe {
            msg_void_ptr3(
                center,
                sel(c"removeObserver:name:object:"),
                observer,
                ptr::null_mut(),
                ns_window,
            );
        }
    }

    /// Follows the window in and out of full screen. Returns false when it can't be followed.
    unsafe fn observe_full_screen(ns_window: *mut c_void) -> bool {
        let (center, observer) = (unsafe { notification_center() }, full_screen_observer());
        if center.is_null() || observer.is_null() {
            return false;
        }
        unsafe {
            // Configuring a window twice must not observe it twice.
            stop_observing_full_screen(ns_window);
            for (handler, name) in [
                (
                    c"willEnterFullScreen:",
                    c"NSWindowWillEnterFullScreenNotification",
                ),
                (
                    c"didExitFullScreen:",
                    c"NSWindowDidExitFullScreenNotification",
                ),
            ] {
                msg_void_ptr4(
                    center,
                    sel(c"addObserver:selector:name:object:"),
                    observer,
                    sel(handler),
                    ns_string(name),
                    ns_window,
                );
            }
        }
        true
    }

    /// Attaches an empty unified `NSToolbar` so macOS 26 (Tahoe) renders Blood Notes with
    /// Apple Notes' 26pt continuous outer window corners, while preserving click-through to
    /// Rune's header controls. The toolbar is off while the window is in full screen.
    pub fn configure_window(window: &WindowHandle) {
        with_ns_window(window, |ns_window| unsafe {
            register_window(ns_window);

            let followed = observe_full_screen(ns_window);
            let mask = msg_usize0(ns_window, sel(c"styleMask"));
            // Without the toolbar the corners are 16pt; with one it can't take off, full screen
            // would cover the header.
            if followed && (mask & NS_WINDOW_STYLE_MASK_FULL_SCREEN) == 0 {
                attach_toolbar(ns_window);
            }

            let toolbar_style_sel = sel(c"setToolbarStyle:");
            if responds_to(ns_window, toolbar_style_sel) {
                msg_void_isize(ns_window, toolbar_style_sel, NS_WINDOW_TOOLBAR_STYLE_UNIFIED);
            }
            let sep_style_sel = sel(c"setTitlebarSeparatorStyle:");
            if responds_to(ns_window, sep_style_sel) {
                msg_void_isize(ns_window, sep_style_sel, NS_TITLEBAR_SEPARATOR_STYLE_NONE);
            }

            install_titlebar_hit_test_hook(ns_window);
        });
    }

    /// Removes the window pointer from the pass-through registry before the native `NSWindow` is
    /// destroyed so a later window reusing the address doesn't inherit it.
    pub fn release_window(window: &WindowHandle) {
        with_ns_window(window, |ns_window| {
            unsafe { stop_observing_full_screen(ns_window) };
            unregister_window(ns_window);
        });
    }
}
