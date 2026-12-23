# Running the Blood Notes server

One server keeps your devices in step and gives AI tools your notes over MCP.

| Path | What it is |
|---|---|
| `GET /health` | Health check, no token needed |
| `POST /api/sync` | Device sync |
| `GET /ws` | Tells devices when there is something to pull |
| `POST /mcp` | MCP over HTTP |

Everything except `/health` needs `Authorization: Bearer <token>`. Make a token with `openssl rand -hex 32`.

| Variable | Flag | Default |
|---|---|---|
| `BLOOD_NOTES_TOKEN` | `--token` | none, required |
| `BLOOD_NOTES_DB` | `--db` | `./blood-notes-server.db` (image: `/data/blood-notes.db`) |
| `PORT` | `--port` | `8787` |
| `HOST` | `--host` | `0.0.0.0` |

## Docker

From the repository root:

```sh
docker build -f deploy/Dockerfile -t blood-notes-server .
docker run -d --name blood-notes --restart unless-stopped \
  -p 8787:8787 -v blood-notes:/data -e BLOOD_NOTES_TOKEN=<token> blood-notes-server
curl http://localhost:8787/health
```

The server speaks plain HTTP. On the internet, put it behind something that adds HTTPS.

## Railway

1. Create a service from this repository.
2. Under **Variables**, set `BLOOD_NOTES_TOKEN=<token>` and `RAILWAY_DOCKERFILE_PATH=deploy/Dockerfile`. Railway sets `PORT` itself.
3. Attach a **volume** mounted at `/data`. Without it, every deploy starts with no notes.
4. Under **Settings**, set the healthcheck path to `/health`, keep one replica, and generate a domain.
5. Deploy, then open `https://<your-domain>/health`.

`railway.toml` holds the build and healthcheck settings for a service that already uses Railway config files (set its config path to `/deploy/railway.toml`). Railway doesn't offer those files to new services and [stops reading them on 2027-01-01](https://docs.railway.com/config-as-code), so new services need the steps above.

## MCP on this computer

`blood-notes-mcp` opens the app's own database, so it needs no server or token. Build it with:

```sh
blood build bn_mcp.main -o blood/mcp/blood-notes-mcp
```

**Claude Desktop** (Settings → Developer → Edit Config), then restart it:

```json
{
  "mcpServers": {
    "blood-notes": {
      "command": "/absolute/path/to/blood/mcp/blood-notes-mcp"
    }
  }
}
```

**T3 Code**: add an MCP server named `blood-notes` with that `command`, or ask an agent in T3 Code to add it.

To use another database, add `"args": ["--db", "/path/to/notes.db"]`.

## MCP through the server

**T3 Code**: add an MCP server with this URL and header. Here `${BLOOD_NOTES_AUTH}` is an environment variable holding `Bearer <token>`:

```json
{
  "url": "https://<your-domain>/mcp",
  "headers": { "Authorization": "${BLOOD_NOTES_AUTH}" }
}
```

**Claude Desktop** config files only start local programs, so go through [`mcp-remote`](https://www.npmjs.com/package/mcp-remote) (needs Node.js):

```json
{
  "mcpServers": {
    "blood-notes": {
      "command": "npx",
      "args": ["-y", "mcp-remote", "https://<your-domain>/mcp", "--header", "Authorization:${BLOOD_NOTES_AUTH}"],
      "env": { "BLOOD_NOTES_AUTH": "Bearer <token>" }
    }
  }
}
```
