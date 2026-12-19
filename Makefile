# Registry image (published by .github/workflows/release.yml) or a local build.
#   make up                      pull and run the latest release
#   make up VERSION=0.2.0        pull and run a given release
#   make up-local                build from this checkout and run
REGISTRY ?= ghcr.io/larexsetch
VERSION  ?= latest

COMPOSE       = WHOGILTY_REGISTRY=$(REGISTRY) WHOGILTY_VERSION=$(VERSION) docker compose
COMPOSE_LOCAL = WHOGILTY_REGISTRY=whogilty WHOGILTY_VERSION=local docker compose

.PHONY: help up pull up-local build down logs ps app runner

help:
	@echo "make up [VERSION=x.y.z]  pull the image from $(REGISTRY) and start"
	@echo "make pull [VERSION=...]  only pull the image"
	@echo "make up-local            build the image locally and start"
	@echo "make build               only build the image locally"
	@echo "make down | logs | ps    stop, follow logs, list containers"
	@echo "make app                 build the application without Docker (target/release/whogilty)"
	@echo "make runner              build the runner: index and evaluations (target/release/whogilty-runner)"

up: pull
	$(COMPOSE) up -d --no-build --remove-orphans

pull:
	$(COMPOSE) pull

up-local:
	$(COMPOSE_LOCAL) up -d --build --remove-orphans

build:
	$(COMPOSE_LOCAL) build

down:
	$(COMPOSE) down

logs:
	$(COMPOSE) logs -f

ps:
	$(COMPOSE) ps

app:
	cargo build --release -p whogilty

runner:
	cargo build --release -p whogilty-runner
