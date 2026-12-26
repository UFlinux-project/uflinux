DOMAIN = uflinux-screencapture
LOCALEDIR ?= /usr/share/locale
POS := $(sort $(wildcard *.po))
.PHONY: pot update check install $(DOMAIN).pot
pot: $(DOMAIN).pot
$(DOMAIN).pot:
	xgettext --from-code=UTF-8 --package-name=$(DOMAIN) --add-comments=Translators: --no-location -L Rust -ktr -ktoggle:2 -kpreference:2 -kcapture_label -kmark -ktranslate -ktrn:1,2 -ktrc:1c,2 -o $@ $$(find ../../core/src/model.rs ../../screencapture/src ../../shared/mutter_capture.rs ../../shared/wayland_capture.rs -name "*.rs" | LC_ALL=C sort)
	xgettext --from-code=UTF-8 --package-name=$(DOMAIN) --add-comments=Translators: --no-location -j -L Desktop -o $@ ../../data/org.uflinux.ScreenCapture.desktop
	sed -i '/^"POT-Creation-Date:/d' $@
update: pot
	@set -e; for po in $(POS); do msgmerge -U --backup=none "$$po" $(DOMAIN).pot; done
check:
	@set -e; while read -r locale; do \
	  case "$$locale" in \#*|"") continue;; esac; test -f "$$locale.po"; \
	done < GNOME-LINGUAS
	@set -e; for po in $(POS); do msgfmt --check -o /dev/null "$$po"; done
	@msgcmp cs.po $(DOMAIN).pot
install: check
	@set -e; for po in $(POS); do \
	  dir="$(DESTDIR)$(LOCALEDIR)/$${po%.po}/LC_MESSAGES"; \
	  mkdir -p "$$dir"; msgfmt "$$po" -o "$$dir/$(DOMAIN).mo"; \
	done

	@set -e; temp=$$(mktemp -d); trap 'rm -rf "$$temp"' EXIT; \
	for po in $(POS); do cp "$$po" "$$temp"; echo "$${po%.po}" >> "$$temp/LINGUAS"; done; \
	sed '/^[A-Za-z][A-Za-z]*\[/d' ../../data/org.uflinux.ScreenCapture.desktop > "$$temp/org.uflinux.ScreenCapture.desktop"; \
	mkdir -p "$(DESTDIR)/usr/share/applications"; \
	msgfmt --desktop -d "$$temp" --template="$$temp/org.uflinux.ScreenCapture.desktop" -o "$(DESTDIR)/usr/share/applications/org.uflinux.ScreenCapture.desktop"
