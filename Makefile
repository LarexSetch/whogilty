# Registry images (published by .github/workflows/release.yml) or a local build.
#   make up                      pull and run the latest release
#   make up VERSION=0.2.0        pull and run a given release
#   make up-local                build from this checkout and run
REGISTRY ?= ghcr.io/larexsetch
VERSION  ?= latest

COMPOSE       = WHOGILTY_REGISTRY=$(REGISTRY) WHOGILTY_VERSION=$(VERSION) docker compose
COMPOSE_LOCAL = WHOGILTY_REGISTRY=whogilty WHOGILTY_VERSION=local docker compose

.PHONY: help up pull up-local build down logs ps mcp

help:
	@echo "make up [VERSION=x.y.z]  pull images from $(REGISTRY) and start"
	@echo "make pull [VERSION=...]  only pull the images"
	@echo "make up-local            build images locally and start"
	@echo "make build               only build the images locally"
	@echo "make down | logs | ps    stop, follow logs, list containers"
	@echo "make mcp                 build the MCP gateway binary (target/release/whogilty-mcp)"

up: pull
	$(COMPOSE) up -d --no-build

pull:
	$(COMPOSE) pull

up-local:
	$(COMPOSE_LOCAL) up -d --build

build:
	$(COMPOSE_LOCAL) build

down:
	$(COMPOSE) down

logs:
	$(COMPOSE) logs -f

ps:
	$(COMPOSE) ps

mcp:
	cargo build --release -p whogilty-mcp
