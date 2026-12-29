DOMAIN = uflinux-oobe
LOCALEDIR ?= /usr/share/locale
POS := $(sort $(wildcard *.po))
.PHONY: pot update check install $(DOMAIN).pot
pot: $(DOMAIN).pot
$(DOMAIN).pot:
	xgettext --from-code=UTF-8 --package-name=$(DOMAIN) --add-comments=Translators: --no-location -L Rust -ktr -kmark -ksetup_msg -ktranslate -ktrn:1,2 -ktrc:1c,2 -krow -kdescription -ksummary:3 -kchoose:2 -kbutton:2 -kdialog:2 -kentry:2 -kentry_row:2 -ksecret:2 -ksecret_row:2 -ksection:2 -kslider_control:3 -kempty -o $@ $$(find ../../shared/ai_wizard.rs ../../shared/locale_ui.rs ../../shared/timezone_ui.rs ../../shared/pages/network.rs ../../shared/pages/network_link.rs ../../core/src/power.rs ../../installer/src ../../installer-core/src ../../installer-tui/src ../../oobe/src -name "*.rs" ! -name uflinux-installer-backend.rs ! -name translation.rs | LC_ALL=C sort)
	xgettext --from-code=UTF-8 --package-name=$(DOMAIN) --add-comments=Translators: --no-location -j -L Python -kInstallError -o $@ ../../oobe/data/uflinux-oobe-apply
	xgettext --from-code=UTF-8 --package-name=$(DOMAIN) --add-comments=Translators: --no-location -j -L Rust -kmark -o $@ ../../core/src/network.rs
	sed -i '/^"POT-Creation-Date:/d' $@
update: pot
	@set -e; for po in $(POS); do msgmerge -U --backup=none "$$po" $(DOMAIN).pot; done
check:
	@set -e; while read -r locale; do \
	  case "$$locale" in \#*|"") continue;; esac; test -f "$$locale.po"; \
	done < GNOME-LINGUAS
	@set -e; for po in $(POS); do msgfmt --check -o /dev/null "$$po"; done
	@set -e; msgcmp cs.po $(DOMAIN).pot
install: check
	@set -e; for po in $(POS); do \
	  dir="$(DESTDIR)$(LOCALEDIR)/$${po%.po}/LC_MESSAGES"; \
	  mkdir -p "$$dir"; msgfmt "$$po" -o "$$dir/$(DOMAIN).mo"; \
	done
