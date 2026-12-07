#!/bin/sh
# Flatpak imports the bundled definitions and their keys while opening the repo.
exec /usr/bin/flatpak remotes --system --columns=name >/dev/null
