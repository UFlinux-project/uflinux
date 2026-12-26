"""Keep the polkit agent down to one C source and one compile per interface.

`polkit-agent.c` used to be compiled a third time by a duplicate `start-menu`
crate and a second time by `desktop`'s own build script. Both extra copies are
gone. The two Settings interfaces each compile it once, through the one script
in `shared/build.rs`: the desktop shell links the copy that `settings-ui` builds
into its library, and the libadwaita window builds its own. These assertions
fail closed if a second source or a third compile comes back, because the
duplication costs a C compile and a link per extra crate on every architecture.
"""
from pathlib import Path
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]
SETTINGS = ROOT / 'settings'
UI_BUILD = SETTINGS / 'ui/build.rs'
APP_BUILD = SETTINGS / 'app/build.rs'
SHARED_BUILD = SETTINGS / 'shared/build.rs'
DESKTOP_MANIFEST = SETTINGS / 'desktop/Cargo.toml'
DESKTOP_MAIN = SETTINGS / 'desktop/src/main.rs'
WINDOW_MAIN = SETTINGS / 'app/src/main.rs'
LAUNCHER = SETTINGS / 'start-menu/src'


class PolkitAgentBuildTests(unittest.TestCase):
    def test_there_is_one_agent_source(self):
        sources = sorted(p.relative_to(SETTINGS).as_posix()
                         for p in SETTINGS.rglob('polkit-agent.c'))
        self.assertEqual(sources, ['shared/polkit-agent.c'],
                         'the agent must exist in exactly one copy')
        self.assertIn('polkit-agent.c', SHARED_BUILD.read_text(),
                      'the shared build script is the only one that names the source')

    def test_only_the_two_interfaces_compile_the_agent(self):
        # A crate compiles the agent when its own build script calls the shared
        # recipe; the recipe itself lives in shared/build.rs, which is included,
        # not run, and only defines the function.
        builders = {}
        for build in SETTINGS.glob('*/build.rs'):
            if build == SHARED_BUILD:
                continue
            script = build.read_text()
            self.assertNotIn('polkit-agent.c', script)
            calls = script.count('native_helpers()')
            if calls:
                builders[build.relative_to(SETTINGS).as_posix()] = calls
        self.assertEqual(builders, {'app/build.rs': 1, 'ui/build.rs': 1},
                         'each interface compiles the agent exactly once, and no other crate does')
        recipe = SHARED_BUILD.read_text()
        self.assertEqual(recipe.count('pub fn native_helpers()'), 1)
        self.assertEqual(recipe.count('"../shared/polkit-agent.c"'), 1)
        for build in (UI_BUILD, APP_BUILD):
            self.assertIn('include!("../shared/build.rs")', build.read_text(),
                          'both interfaces share one script')

    def test_the_desktop_links_the_agent_without_its_own_compiler(self):
        manifest = tomllib.loads(DESKTOP_MANIFEST.read_text())
        self.assertNotIn('build-dependencies', manifest,
                         'desktop no longer compiles C, so it must not carry cc or pkg-config')

    def test_the_launcher_stays_a_module_of_the_desktop(self):
        self.assertFalse((SETTINGS / 'start-menu/Cargo.toml').exists(),
                         'start-menu is not a crate of its own anymore')
        self.assertFalse((SETTINGS / 'install-core').exists(),
                         'the unused install-core library was removed')
        for name in ('catalog.rs', 'menu.rs', 'widgets.rs'):
            self.assertTrue((LAUNCHER / name).is_file())
        main = DESKTOP_MAIN.read_text()
        for name in ('catalog.rs', 'menu.rs', 'widgets.rs'):
            self.assertIn(f'../../start-menu/src/{name}', main,
                          f'desktop must still build {name} into the panel binary')

    def test_the_legacy_start_menu_command_reaches_the_desktop(self):
        body = WINDOW_MAIN.read_text()
        self.assertIn('"--start-menu"', body)
        self.assertIn('Command::new("uflinux-desktop")', body,
                      'key bindings for uflinux-start-menu must be handed to the desktop binary')
        self.assertNotIn('uflinux-start-menu', body,
                         'no packaged binary provides uflinux-start-menu anymore')


if __name__ == '__main__':
    unittest.main()
