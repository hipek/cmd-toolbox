.PHONY: build install test

build:
	cargo build --release --locked

test:
	cargo test

install: build
	install -m 755 target/release/artcraft-cli-updater ~/bin/artcraft-cli-updater
