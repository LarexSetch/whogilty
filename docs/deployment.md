# Deployment

The short way to build and run is in the [README](../README.md#build-and-run).

## Docker

```bash
mkdir -p data
cp config.example.yaml data/config.yaml   # set models, database and project
make up                    # pull the latest release image from ghcr.io and start
make up VERSION=0.2.0      # or a given release
make up-local              # or build the image from this checkout and start
```

* UI: <http://localhost:2033/>
* API: <http://localhost:2033/api/...>
* MCP: <http://localhost:2033/mcp>
* A model server on the host is `http://host.docker.internal:<port>` in the config, not `localhost`.
* The port is published only on this computer.
* After a change of the embedding model: `docker compose stop`, `docker compose run --rm whogilty whogilty reindex`, then
  `make up` or `make up-local` again. For a local image, set the variables of the `Makefile` for both commands too.
* For `projectRoot`, mount the project in `docker-compose.yml` and use the path inside the container.
* The config and databases live in the mounted folder `./data/`. Starting a task saves a copy of the project database,
  without tasks and the structure of files, in `./data/snapshots/`; deleting the task removes it. Approving graph changes saves a backup of the whole database
  there, `before-<evaluation id>.sqlite`, which is kept until you delete it.
* Git ignores everything in `./data/` except `whogilty.sqlite`, the shared graph of whogilty itself. To use it, set
  `database: "./whogilty.sqlite"` in the config. Stop whogilty before you commit it: recent changes may be only in the
  `-wal` file, which git ignores.

`make up` uses `ghcr.io/larexsetch/whogilty` (linux/amd64); set `REGISTRY=...` for another registry. `make up-local` tags
its image `whogilty/whogilty:local`. Stop with `make down`; `make help` lists the other targets.

Check that it is up:

```bash
curl http://localhost:2033/health
curl http://localhost:2033/api/graph
```

## Without Docker

```bash
make app    # cargo build --release -p whogilty; also builds the UI with npm
CONFIG_PATH=data/config.yaml target/release/whogilty
```

With `WHOGILTY_UI_DIST=<folder>` the build takes a UI that is already built, and needs no Node.js.

## Upgrading

### From Several Projects

One whogilty works with one project now:

* Keep one entry in `config`. Another number of entries stops the start. Run another whogilty, with its own config and
  `appHost`, for each other project; its database can be used as it is.
* Remove `?project=<name>` from the addresses of clients and `PROJECT_NAME` from the stdio gateway. Both are **ignored**
  now, so check that every client has the address of the right whogilty.
* `GET /api/project` is gone. Remove `projectName` from `runner.yaml`, which is now refused.

### From Two Databases

Older versions kept the structure of files in a second database,
`<projectRoot>/.whogilty/database/files-structure.sqlite` or `structureDatabase`. Stop whogilty, move it into the project
database once for each project, and remove `structureDatabase` from the config, which is now refused:

```bash
scripts/merge_databases.py data/project-a.sqlite /path/to/project-a
```

The script needs Python 3.9+, saves the project database as `<database>.before-merge` first and never changes the
structure database. Without it whogilty indexes the files again, which repeats the requests to the models.

### From the Separate Containers

* Add `models` to `data/config.yaml`: the embedding model is no longer part of the image. With another model than
  `multilingual-e5-small`, run `whogilty reindex` once.
* Remove every `api_token`. `config` has exactly one entry.
* Clients no longer send a token; remove `API_TOKEN` from the stdio gateway.
* `docker-compose.yml` has no Traefik route any more: without authentication it must not be public.
* The port is 2033, not 8080. `make up` removes the old `backend`, `ui` and `router` containers.
* Agents use `http://<host>:2033/mcp`; the stdio gateway still works with the new `API_URL`.
