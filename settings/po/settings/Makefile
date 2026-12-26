DOMAIN = uflinux-settings
LOCALEDIR ?= /usr/share/locale
POS := $(sort $(wildcard *.po))
.PHONY: pot update check install $(DOMAIN).pot
pot: $(DOMAIN).pot
$(DOMAIN).pot:
	xgettext --from-code=UTF-8 --package-name=$(DOMAIN) --add-comments=Translators: --no-location -L Rust -ktr -kaction_button:2 -kcapture_label -kui_label -ksummary:3 -kchoose:2 -kmark -ktranslate -ktrn:1,2 -kdngettext:2,3 -ktrc:1c,2 -krow -kdescription -ktitle -kbutton:2 -kgroup_box -kgroup:2 -kcombo_row:2 -kslider:4 -ktoggle:4 -ktoggle_with_icon:4 -kchoice:3 -kswitch!:2 -kentry:2 -kentry_row:2 -ksecret:2 -ksecret_row:2 -ksection:2 -kslider_control:3 -kdialog:2 -kempty -kinfo:1 -o $@ $$(find ../../core/src/model.rs ../../core/src/power.rs ../../app/src ../../shared ../../start-menu/src ../../desktop/src ../../daemon/src/ctl.rs -name "*.rs" | LC_ALL=C sort)
	xgettext --from-code=UTF-8 --package-name=$(DOMAIN) --no-location -j -L Rust -ktr -kmark -kbutton -kicon:2 -o $@ ../../lockscreen/src/*.rs
	xgettext --from-code=UTF-8 --package-name=$(DOMAIN) --add-comments=Translators: --no-location -j -L Rust -kmark -kinfo:2 -kcontrol:2 -klevel:1 -o $@ $$(find ../../daemon/src/bin/devices -name "*.rs" | LC_ALL=C sort)
	xgettext --from-code=UTF-8 --package-name=$(DOMAIN) --add-comments=Translators: --no-location -j -L Rust -kmark -o $@ $$(find ../../daemon/src/audio.rs ../../daemon/src/bluetooth.rs ../../daemon/src/capture.rs ../../daemon/src/devices.rs ../../daemon/src/display.rs ../../daemon/src/nvidia.rs ../../daemon/src/printing.rs ../../daemon/src/rdp.rs ../../daemon/src/session.rs -name "*.rs" | LC_ALL=C sort) $$(find ../../daemon/src/bluetooth ../../daemon/src/session -name "*.rs" | LC_ALL=C sort)
	xgettext --from-code=UTF-8 --package-name=$(DOMAIN) --add-comments=Translators: --no-location -j -L Rust -kmark -o $@ $$(find ../../core/src ../../system/src -name "*.rs" | LC_ALL=C sort)
	xgettext --from-code=UTF-8 --package-name=$(DOMAIN) --add-comments=Translators: --no-location -j -L Desktop -o $@ ../../data/org.uflinux.Settings.desktop
	xgettext --its=its/metadata.its --from-code=UTF-8 --no-location -j -o $@ ../../data/org.uflinux.settings.policy
	xgettext --its=its/metadata.its --from-code=UTF-8 --no-location -j -o $@ ../../data/metainfo/org.uflinux.Settings.metainfo.xml
	xgettext --from-code=UTF-8 --no-location -j -L Shell --keyword --keyword=gettext:2 -o $@ ../../../aports/uflinux/uflinux-lock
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
	sed '/^[A-Za-z][A-Za-z]*\[/d' ../../data/org.uflinux.Settings.desktop > "$$temp/org.uflinux.Settings.desktop"; \
	mkdir -p "$(DESTDIR)/usr/share/applications"; \
	msgfmt --desktop -d "$$temp" --template="$$temp/org.uflinux.Settings.desktop" -o "$(DESTDIR)/usr/share/applications/org.uflinux.Settings.desktop"

	@set -e; temp=$$(mktemp -d); trap 'rm -rf "$$temp"' EXIT; \
	for po in $(POS); do cp "$$po" "$$temp"; echo "$${po%.po}" >> "$$temp/LINGUAS"; done; \
	sed '/^[[:space:]]*<[^>]* xml:lang=/d' ../../data/org.uflinux.settings.policy > "$$temp/org.uflinux.settings.policy"; \
	mkdir -p "$(DESTDIR)/usr/share/polkit-1/actions"; \
	GETTEXTDATADIRS="$(CURDIR)" msgfmt --xml -d "$$temp" --template="$$temp/org.uflinux.settings.policy" -o "$(DESTDIR)/usr/share/polkit-1/actions/org.uflinux.settings.policy"

	@set -e; temp=$$(mktemp -d); trap 'rm -rf "$$temp"' EXIT; \
	for po in $(POS); do cp "$$po" "$$temp"; echo "$${po%.po}" >> "$$temp/LINGUAS"; done; \
	sed '/^[[:space:]]*<[^>]* xml:lang=/d' ../../data/metainfo/org.uflinux.Settings.metainfo.xml > "$$temp/org.uflinux.Settings.metainfo.xml"; \
	mkdir -p "$(DESTDIR)/usr/share/metainfo"; \
	GETTEXTDATADIRS="$(CURDIR)" msgfmt --xml -d "$$temp" --template="$$temp/org.uflinux.Settings.metainfo.xml" -o "$(DESTDIR)/usr/share/metainfo/org.uflinux.Settings.metainfo.xml"
