<!-- Summarize this release here, then delete this comment. -->

**To run it (Windows 10 or 11, 64-bit):** download `dynamics-lab-{{VERSION}}-windows-x64.zip`, extract the whole zip, and double-click `dynamics-lab.exe`.

- The program is not code-signed, so Windows may show "Windows protected your PC". Choose **More info**, then **Run anyway**. The `.sha256` file lets you check the download first.

**To run it on Linux (experimental, 64-bit x86):** download `dynamics-lab-{{VERSION}}-linux-x64.tar.gz`, extract it with `tar -xzf`, and run `./dynamics-lab` in the extracted folder.

- Needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 or later), ALSA and a Vulkan graphics driver. Only tested on Ubuntu 22.04 with X11 and an NVIDIA card.

**On both:**

- FFmpeg is optional and not included. You need it on PATH for MP4 export and for loading music other than WAV.
- Settings and exports are kept in `%LOCALAPPDATA%\DynamicsLab` on Windows and `~/.local/share/dynamics-lab` on Linux.

## Changes

- 

## Help and community

Need help or have a question? Join us on Discord: https://discord.gg/8zNyXcF5xv
