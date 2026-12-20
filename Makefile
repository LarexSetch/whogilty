.PHONY: help build test backend runner ui-dev

help:
	@echo "make build     build the UI and the release binaries (target/release)"
	@echo "make test      check and test everything"
	@echo "make backend   run the backend with the built UI on http://127.0.0.1:8080"
	@echo "make runner    run a runner; needs RUNNER_TOKEN=... from the UI"
	@echo "make ui-dev    run the UI with live reload next to 'make backend'"

ui/node_modules: ui/package-lock.json
	cd ui && npm ci
	touch $@

build: ui/node_modules
	cd ui && npm run build
	cargo build --release

test: ui/node_modules
	cargo test
	cd ui && npm run build

backend:
	cargo run --release -p whogilty-backend

runner:
	cargo run --release -p whogilty-runner

ui-dev: ui/node_modules
	cd ui && npm run dev
