DOMAINS ?= settings installer oobe portal screencapture haptics
.PHONY: pot update check install
pot update check install:
	@set -e; for d in $(DOMAINS); do $(MAKE) -C "$$d" $@; done
