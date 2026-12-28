// Run through ./build.sh. cell.txt is the only artwork.
// icon.png is the masked macOS icon; bleed.png is the unmasked 108dp Android adaptive canvas.
#include <cairo.h>
#include <algorithm>
#include <cmath>
#include <fstream>
#include <stdexcept>
#include <string>
#include <vector>
using namespace std;

void render(const vector<string>& rows, bool bleed) {
    auto image = cairo_image_surface_create(CAIRO_FORMAT_ARGB32,2048,2048);
    auto c = cairo_create(image);
    cairo_scale(c,2,2);
    if(!bleed) {
        // Rounded macOS mask, 896 units wide.
        for(int i=0;i<1024;i++){
            double a=2*M_PI*i/1024, x=cos(a), y=sin(a);
            double scale=207.36/pow(pow(abs(x),2.4)+pow(abs(y),2.4),1/2.4);
            cairo_line_to(c,512+copysign(240.64,x)+scale*x,512+copysign(240.64,y)+scale*y);
        }
        cairo_close_path(c);
        cairo_clip(c);
    }
    cairo_set_source_rgb(c,.037,.036,.048);
    cairo_paint(c);
    if(bleed){
        // The 896-unit icon square maps to the 72dp viewport of the 108dp canvas.
        cairo_translate(c,512,512);
        cairo_scale(c,1024./1344,1024./1344);
        cairo_translate(c,-512,-512);
    }
    const string ramp=".:;-~=+!*oxOX%#@";
    cairo_select_font_face(c,"DejaVu Sans Mono",CAIRO_FONT_SLANT_NORMAL,CAIRO_FONT_WEIGHT_BOLD);
    cairo_set_font_size(c,12.3);
    for(size_t j=0;j<rows.size();j++) for(size_t i=0;i<rows[j].size();i++){
        char ch=rows[j][i];
        if(ch==' ') continue;
        double x=713.728+(double(i)-88.5)*6.5;
        double y=354.304+(double(j)-41.5)*11.7;
        // Offset by at most half a line to align neighboring glyphs on curved baselines.
        double t=(x-410)/500;
        y-=remainder(178*t*t,11.7);
        auto index=ramp.find(ch);
        double value=index==string::npos?.65:(index+.5)/16.;
        double hot=pow(value,9);
        cairo_set_source_rgb(c,min(1.,.21+1.65*value),.015+.76*hot,.085+.68*hot);
        cairo_save(c);
        cairo_translate(c,x,y);
        cairo_rotate(c,atan(-.712*t));
        char s[]={ch,0};
        cairo_text_extents_t ext;
        cairo_text_extents(c,s,&ext);
        cairo_move_to(c,-ext.x_advance*.5,3.2);
        cairo_show_text(c,s);
        cairo_restore(c);
    }
    auto status=cairo_surface_write_to_png(image,bleed?"bleed.png":"icon.png");
    cairo_destroy(c);
    cairo_surface_destroy(image);
    if(status!=CAIRO_STATUS_SUCCESS)throw runtime_error(cairo_status_to_string(status));
}

int main(){
    ifstream in("cell.txt");
    vector<string> rows;
    for(string line;getline(in,line);){
        if(!line.empty() && line.back()=='\r')line.pop_back();
        if(line.size()>178 || any_of(line.begin(),line.end(),[](unsigned char ch){return ch<32 || ch>126;}))
            throw runtime_error("Use printable ASCII and at most 178 columns");
        rows.push_back(line);
    }
    if(rows.size()!=84)throw runtime_error("Expected 84 rows in cell.txt");
    render(rows,false);
    render(rows,true);
}
