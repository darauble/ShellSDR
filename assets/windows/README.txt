ShellSDR Client
===============

A window into a ShellSDR that shares its screen: you see and use it as if
you sat at its terminal, and hear its audio here.

On the ShellSDR machine
-----------------------
In the Source module, turn sharing on (Share) and note its address and port
(7373 unless changed) and the token, if one is set.

Here
----
1. Start "ShellSDR Client" from the Start menu.
2. Fill in Name (anything you like, e.g. "ShellSDR on the Pi, HFDL"),
   Address (192.168.1.20 or 192.168.1.20:7373), Token and Audio, then
   Save. Saved servers are listed on the left; double-click one to connect.
3. Connect. The bar on top: Disconnect, the link's speed, the audio's
   compression (Opus or PCM), Mute and the volume.
   Ctrl+= / Ctrl+- / Ctrl+0: larger / smaller / normal text.

The saved servers are kept in %APPDATA%\ShellSDR\client.toml (tokens in
plain text). The uninstaller asks whether to remove them.

The link is not encrypted: across the internet use a VPN or an SSH tunnel.

Licences: ShellSDR is GPL-3.0-or-later (COPYING.txt); Opus (opus.dll) and
the DejaVu Sans Mono font are under their own licences (licenses folder).
The Rust crates compiled into the program are listed with their licences in
licenses\THIRD-PARTY.md, the MinGW-w64 runtime's notices are in
licenses\mingw-w64-runtime-copyright.txt.
