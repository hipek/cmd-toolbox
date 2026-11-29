.PHONY: build install

build:
	cargo build --release --locked

install: build
	install -m 755 target/release/artcraft-cli-updater ~/bin/artcraft-cli-updater
