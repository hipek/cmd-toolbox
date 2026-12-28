.PHONY: build install test clean help

help:
	@echo "Available tasks:"
	@awk -F: '/^[[:alnum:]_-]+:/ { print "  make " $$1 }' Makefile | sort -u

build:
	$(MAKE) -C video-project-creator build
	$(MAKE) -C twitch-video-project build
	$(MAKE) -C artcraft-cli-updater build

install: build
	$(MAKE) -C video-project-creator install
	$(MAKE) -C twitch-video-project install
	$(MAKE) -C artcraft-cli-updater install

test:
	$(MAKE) -C video-project-creator test
	$(MAKE) -C twitch-video-project test
	$(MAKE) -C artcraft-cli-updater test

clean:
	find . -type d -name target -exec rm -rf {} + 2>/dev/null || true
