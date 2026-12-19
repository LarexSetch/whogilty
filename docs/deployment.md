# Deployment

The short way to build and run is in the [README](../README.md#build-and-run).

## Docker

```bash
mkdir -p data
cp config.example.yaml data/config.yaml   # set project, database and embedding model
make up                    # pull the latest release image from ghcr.io and start
make up VERSION=0.2.0      # or a given release
make up-local              # or build the image from this checkout and start
```

* UI: <http://localhost:2033/>
* API: <http://localhost:2033/api/...>
* MCP: <http://localhost:2033/mcp>
* The embedding model `multilingual-e5-small` runs in the container `embedding`, at `http://localhost:11434/v1` in the
  config. It shares the network of whogilty and listens on its loopback only, so nothing else can reach it. It needs
  about 1.2 GB of memory and downloads the model on the first start; until it is ready, searches and graph changes fail.
* Another model server on the host is `http://host.docker.internal:<port>` in the config, not `localhost`.
* The port is published only on this computer. From outside, Traefik serves <https://whogilty.airux.org> and asks for a
  password, see [Traefik](#traefik).
* After a change of the embedding model: `docker compose stop`, `docker compose run --rm whogilty whogilty reindex`, then
  `make up` or `make up-local` again. For a local image, set the variables of the `Makefile` for both commands too.
* The project itself is not mounted: `whogilty-runner index` sends the [structure of its files](file-structure.md#indexing).
* The config and databases live in the mounted folder `./data/`. Starting a task saves a copy of the project database,
  without tasks, in `./data/snapshots/`; deleting the task removes it. Approving graph changes saves a backup of the whole database
  there, `before-<evaluation id>.sqlite`, which is kept until you delete it.

`make up` uses `ghcr.io/larexsetch/whogilty` (linux/amd64); set `REGISTRY=...` for another registry. `make up-local` tags
its image `whogilty/whogilty:local`. Stop with `make down`; `make help` lists the other targets.

Check that it is up:

```bash
curl http://localhost:2033/health
curl http://localhost:2033/api/graph
```

### Traefik

The labels in `docker-compose.yml` route `whogilty.airux.org` to the container through the external network `proxy`
(once: `docker network create proxy`). whogilty has no authentication, so Traefik asks for a user and password. Compose
does not start without them in `.env`, which git ignores. Keep the single quotes, the hash contains `$`:

```bash
echo "WHOGILTY_BASIC_AUTH='admin:$(openssl passwd -apr1)'" >> .env
```

Remote agents use `https://whogilty.airux.org/mcp` with the header `Authorization: Basic <base64 of user:password>`.

## Without Docker

```bash
make app    # cargo build --release -p whogilty; also builds the UI with npm
CONFIG_PATH=data/config.yaml target/release/whogilty
```

With `WHOGILTY_UI_DIST=<folder>` the build takes a UI that is already built, and needs no Node.js.

## Upgrading

**Save the `*.sqlite` files in `data/` first**: a new version can change them, and an older one cannot read them then.

### From a Config with Lists

One application is one project, so `config` and `models` are gone. Move `projectName` and `database` to the top level, and
the model of the kind `embedding` to `embedding: {host, token, name}`, without `kind`. In `runner.yaml` only `models`
becomes `embedding`; `projects` stays a list, because one runner can serve several applications.

### From a Server That Read the Project

* Remove `projectRoot` and the model of the kind `summary` from the config, and the mounted project from
  `docker-compose.yml`.
* Build the runner with `make runner` and run `whogilty-runner index` in the project once. Old descriptions made by a model
  are not used. The old tables `structure_*` stay in the database without any use.
* The program `whogilty-mcp` is gone. Agents connect to `http://localhost:2033/mcp`.
* Remove `gateway` from `runner.yaml`; it is ignored.
* Snapshots of older tasks have no structure: in their evaluations the structure tools find nothing.

### From Several Projects

One whogilty works with one project now:

* Keep one project in the config. Run another whogilty, with its own config and
  `appHost`, for each other project; its database can be used as it is.
* Remove `?project=<name>` from the addresses of clients: it is **ignored** now, so check that every client has the address of the right whogilty.
* `GET /api/project` is gone. Remove `projectName` from `runner.yaml`, which is now refused.

### From the Separate Containers

* Add `embedding` to `data/config.yaml`: the embedding model is no longer part of the image. With another model than
  `multilingual-e5-small`, run `whogilty reindex` once.
* Remove every `api_token`.
* Clients no longer send a token.
* The Traefik route needs `WHOGILTY_BASIC_AUTH` in `.env`, see [Traefik](#traefik).
* The port is 2033, not 8080. `make up` removes the old `backend`, `ui` and `router` containers.
* Agents use `http://<host>:2033/mcp`.
