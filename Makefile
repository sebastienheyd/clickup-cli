CARGO ?= cargo

.PHONY: install build test lint

install:
	$(CARGO) install --path . --locked

build:
	$(CARGO) build --release

test:
	$(CARGO) test

lint:
	$(CARGO) fmt --check
	$(CARGO) clippy --all-targets -- -D warnings
