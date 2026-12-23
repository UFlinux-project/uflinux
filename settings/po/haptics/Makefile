DOMAIN = uflinux-haptics
LOCALEDIR ?= /usr/share/locale
POS := $(sort $(wildcard *.po))
.PHONY: pot update check install $(DOMAIN).pot
pot: $(DOMAIN).pot
$(DOMAIN).pot:
	xgettext --from-code=UTF-8 --package-name=$(DOMAIN) --add-comments=Translators: --no-location -L Rust -khtr -khmark -kaction:2 -khint -kchoose_group:3 -o $@ ../../shared/pages/haptics.rs ../../haptics/src/main.rs
	sed -i '/^"POT-Creation-Date:/d' $@
update: pot
	@set -e; for po in $(POS); do msgmerge -U --backup=none "$$po" $(DOMAIN).pot; done
check:
	@set -e; while read -r locale; do \
	  case "$$locale" in \#*|"") continue;; esac; test -f "$$locale.po"; \
	done < ../settings/GNOME-LINGUAS
	@set -e; for po in $(POS); do \
	  msgfmt --check -o /dev/null "$$po"; msgcmp "$$po" $(DOMAIN).pot; \
	done
install: check
	@set -e; for po in $(POS); do \
	  dir="$(DESTDIR)$(LOCALEDIR)/$${po%.po}/LC_MESSAGES"; \
	  mkdir -p "$$dir"; msgfmt "$$po" -o "$$dir/$(DOMAIN).mo"; \
	done
