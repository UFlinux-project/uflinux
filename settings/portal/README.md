# UFLinux desktop portal

The protocol handlers were ported from the LGPL-2.1-only GTK4 portal at
JohnRTitor/xdg-desktop-portal-gtk4@3eed6c0a02100f86cab0ec989f7ef5d0e3eb971d,
including UFLinux's X11 window ID and window button layout patches. See LICENSE.
The backend shares the desktop's GTK main context and delegates file picking
to UFLinux Files over its private Picker1 interface.
