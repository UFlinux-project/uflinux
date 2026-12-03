//! Boot policy: the `/etc/uflinux/boot.conf` record, the in-place rewrite of the
//! `mitigations=` token in a kernel command line, and the rewrite of the
//! `set uflinux_menu=` line that decides whether a GRUB configuration draws a
//! menu at all.
//!
//! UFLinux ships mitigations switched off, which is what the boot-entry
//! generator appends when this file is missing or unreadable, and it ships the
//! menu shown, because the media that carries the file is the machine worth
//! choosing an entry on. Settings only ever writes the two tokens the generator
//! understands for each key, so a hand-edited file with anything else in it is
//! reported as the default rather than being rewritten behind the user's back.
use crate::*;
use std::{fs, path::Path};

pub const POLICY: &str = "/etc/uflinux/boot.conf";

/// Reads the policy, defaulting to the shipped values when the file is absent.
pub fn read_policy(path: &Path) -> BootPolicy {
    fs::read_to_string(path)
        .ok()
        .map(|text| parse_policy(&text))
        .unwrap_or_default()
}
/// Every token of one policy file, each key keeping its last record so the
/// parser and the generator agree on a file that was edited by hand.
pub fn parse_policy(text: &str) -> BootPolicy {
    let record = |key: &str| {
        text.lines()
            .filter_map(|line| line.split_once('='))
            .filter(|(name, _)| name.trim() == key)
            .last()
            .map(|(_, value)| value)
    };
    BootPolicy {
        // A key that is present but unreadable is the default, not an error: the
        // shipped value is the one that cannot cost speed or hide an entry.
        mitigations: record("mitigations")
            .and_then(|value| Mitigations::parse(value).ok())
            .unwrap_or_default(),
        boot_menu: record("boot_menu")
            .and_then(|value| BootMenu::parse(value).ok())
            .unwrap_or_default(),
    }
}
pub fn render_policy(policy: BootPolicy) -> String {
    format!(
        "# UFLinux boot policy, applied by /usr/libexec/uflinux-boot-menu on the\n\
         # next restart. mitigations=off favours throughput; mitigations=auto lets\n\
         # the kernel enable its CPU vulnerability mitigations. boot_menu=hidden\n\
         # boots straight through GRUB; boot_menu=menu shows the entries.\n\
         mitigations={}\n\
         boot_menu={}\n",
        policy.mitigations.name(),
        policy.boot_menu.name()
    )
}

/// The line a generated GRUB configuration uses to say whether it draws a menu.
pub const MENU_LINE: &str = "set uflinux_menu=";

/// The menu state a `set uflinux_menu=` line records, and `None` for every other
/// line, including one whose digit makes no sense.
pub fn menu_line_value(line: &str) -> Option<BootMenu> {
    let body = line.trim().strip_prefix(MENU_LINE)?;
    BootMenu::from_digit(body).ok()
}

/// Rewrites the `set uflinux_menu=` line, keeping its indentation. `None` means
/// the line already asks for `value`, which is what makes a rewrite idempotent
/// enough for the helper to verify its own work by reading it back.
pub fn rewrite_menu_line(line: &str, value: BootMenu) -> Option<String> {
    let indent = &line[..line.len() - line.trim_start().len()];
    let wanted = format!("{indent}{MENU_LINE}{}", value.digit());
    (wanted != line).then_some(wanted)
}

/// Rewrites the `mitigations=` token of one kernel command line, keeping every
/// other argument and all of the original spacing. A line that carries the
/// token twice keeps the first occurrence and loses the rest. `None` means the
/// line already asks for `value`.
pub fn rewrite_arguments(line: &str, value: Mitigations) -> Option<String> {
    let token = format!("mitigations={}", value.name());
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut cursor = 0;
    let mut seen = false;
    let mut dropped = false;
    // Start of the whitespace run pushed most recently, so that a dropped
    // duplicate does not leave the gap it was separated from its neighbour by.
    let mut gap = 0;
    while cursor < bytes.len() {
        if !bytes[cursor].is_ascii_whitespace() {
            let end = bytes[cursor..]
                .iter()
                .position(|b| b.is_ascii_whitespace())
                .map_or(bytes.len(), |offset| cursor + offset);
            let word = &line[cursor..end];
            if word.starts_with("mitigations=") {
                if seen {
                    out.truncate(gap);
                    dropped = true;
                } else {
                    seen = true;
                    out.push_str(&token);
                }
                cursor = end;
                continue;
            }
            out.push_str(word);
            cursor = end;
            continue;
        }
        if !out.ends_with(char::is_whitespace) {
            gap = out.len();
        }
        out.push(bytes[cursor] as char);
        cursor += 1;
    }
    if dropped {
        if !line.starts_with(char::is_whitespace) {
            out = out.trim_start().to_string();
        }
        if !line.ends_with(char::is_whitespace) {
            out.truncate(out.trim_end().len());
        }
    }
    if seen {
        return (out != line).then_some(out);
    }
    if line.trim().is_empty() {
        return Some(token);
    }
    Some(format!("{out} {token}"))
}

/// The `mitigations=` token a command line asks for, if it carries one.
pub fn arguments_value(line: &str) -> Option<Mitigations> {
    line.split_whitespace()
        .filter_map(|word| word.strip_prefix("mitigations="))
        .last()
        .and_then(|value| Mitigations::parse(value).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_files_default_to_the_safe_choice() {
        assert_eq!(parse_policy("").mitigations, Mitigations::Off);
        assert_eq!(parse_policy("").boot_menu, BootMenu::Menu);
        assert_eq!(
            parse_policy("# only a comment\n").mitigations,
            Mitigations::Off
        );
        assert_eq!(
            parse_policy("mitigations=spectre\n").mitigations,
            Mitigations::Off
        );
        assert_eq!(
            parse_policy("boot_menu=somewhat\n").boot_menu,
            BootMenu::Menu
        );
        assert_eq!(
            parse_policy("mitigations=auto\n").mitigations,
            Mitigations::Auto
        );
        assert_eq!(
            parse_policy("mitigations = auto \n").mitigations,
            Mitigations::Auto
        );
        assert_eq!(
            parse_policy("boot_menu=hidden\n").boot_menu,
            BootMenu::Hidden
        );
        // The last record wins, matching the generator's parser.
        assert_eq!(
            parse_policy("mitigations=auto\nmitigations=off\n").mitigations,
            Mitigations::Off
        );
        // One key never disturbs the other, whichever order the file lists them
        // in, since the installer writes mitigations first and Settings may have
        // rewritten only the menu since.
        assert_eq!(
            parse_policy("boot_menu=hidden\nmitigations=auto\n"),
            BootPolicy {
                mitigations: Mitigations::Auto,
                boot_menu: BootMenu::Hidden
            }
        );
    }

    #[test]
    fn rendered_policy_parses_back() {
        for mitigations in [Mitigations::Off, Mitigations::Auto] {
            for boot_menu in [BootMenu::Menu, BootMenu::Hidden] {
                let text = render_policy(BootPolicy {
                    mitigations,
                    boot_menu,
                });
                assert!(text.starts_with('#'));
                assert_eq!(
                    parse_policy(&text),
                    BootPolicy {
                        mitigations,
                        boot_menu
                    }
                );
            }
        }
    }

    #[test]
    fn a_menu_line_is_read_and_rewritten_in_place() {
        assert_eq!(
            menu_line_value("set uflinux_menu=0"),
            Some(BootMenu::Hidden)
        );
        assert_eq!(
            menu_line_value("\tset uflinux_menu=1"),
            Some(BootMenu::Menu)
        );
        // A configuration written by a release that always showed its menu, and
        // a line whose digit means nothing, both stay out of the record.
        assert_eq!(menu_line_value("set timeout=5"), None);
        assert_eq!(menu_line_value("set uflinux_menu=yes"), None);
        assert_eq!(
            rewrite_menu_line("\tset uflinux_menu=1", BootMenu::Hidden).as_deref(),
            Some("\tset uflinux_menu=0")
        );
        assert_eq!(
            rewrite_menu_line("set uflinux_menu=0", BootMenu::Hidden),
            None,
            "already asking for the requested state"
        );
    }

    #[test]
    fn a_missing_token_is_appended() {
        let line = "root=UUID=1234 rw quiet splash";
        assert_eq!(
            rewrite_arguments(line, Mitigations::Off).as_deref(),
            Some("root=UUID=1234 rw quiet splash mitigations=off")
        );
        assert_eq!(arguments_value(line), None);
    }

    #[test]
    fn an_existing_token_is_replaced_in_place() {
        let line = "root=UUID=1234 mitigations=auto console=ttyS0,115200";
        assert_eq!(
            rewrite_arguments(line, Mitigations::Off).as_deref(),
            Some("root=UUID=1234 mitigations=off console=ttyS0,115200")
        );
        assert_eq!(
            rewrite_arguments(line, Mitigations::Auto),
            None,
            "already asking for the requested value"
        );
        assert_eq!(arguments_value(line), Some(Mitigations::Auto));
    }

    #[test]
    fn spacing_and_tabs_survive_the_rewrite() {
        let line = "\tAPPEND\troot=/dev/mmcblk0p2\tmitigations=off\t";
        assert_eq!(
            rewrite_arguments(line, Mitigations::Auto).as_deref(),
            Some("\tAPPEND\troot=/dev/mmcblk0p2\tmitigations=auto\t")
        );
    }

    #[test]
    fn a_duplicate_token_is_dropped() {
        let line = "mitigations=auto root=/dev/sda2 mitigations=off";
        assert_eq!(
            rewrite_arguments(line, Mitigations::Auto).as_deref(),
            Some("mitigations=auto root=/dev/sda2")
        );
    }

    #[test]
    fn an_unrelated_word_is_not_mistaken_for_the_token() {
        let line = "mitigation_disclosure=auto root=/dev/sda2";
        assert_eq!(arguments_value(line), None);
        assert_eq!(
            rewrite_arguments(line, Mitigations::Off).as_deref(),
            Some("mitigation_disclosure=auto root=/dev/sda2 mitigations=off")
        );
    }

    #[test]
    fn snapshots_without_a_boot_section_are_accepted() {
        // A daemon built without this page still sends a snapshot without it.
        let mut value = serde_json::to_value(Snapshot::default()).unwrap();
        value.as_object_mut().unwrap().remove("boot");
        let snapshot = serde_json::from_value::<Snapshot>(value).unwrap();
        assert!(!snapshot.boot.available);
        assert_eq!(snapshot.boot.configured, Mitigations::Off);
        assert_eq!(snapshot.boot.applied, None);
        // A daemon that knows the mitigations page but not the menu one sends a
        // boot section without the new half of it.
        let mut value = serde_json::to_value(Snapshot::default()).unwrap();
        value["boot"].as_object_mut().unwrap().remove("menu");
        let snapshot = serde_json::from_value::<Snapshot>(value).unwrap();
        assert!(!snapshot.boot.menu.available);
        assert_eq!(snapshot.boot.menu.configured, BootMenu::Menu);
    }
}
