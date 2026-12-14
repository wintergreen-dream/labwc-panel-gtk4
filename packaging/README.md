# Linux packages

The [Linux packages workflow](../.github/workflows/release.yml) builds x86-64 packages in Arch Linux, Manjaro Stable, Debian 13, and Fedora 44 containers. It installs each package in a fresh container and checks that the installed binary reports its version. The installation check does not require a graphical session.

Pull requests that change the packaging files and manually started runs produce downloadable Actions artifacts. To prepare a release, push a tag in the form vX.Y.Z that matches the version in Cargo.toml. When all jobs pass, the workflow creates a draft release with the packages and SHA256SUMS. Review and publish the draft from GitHub Releases.

Install a matching package with pacman -U on Arch Linux or Manjaro, apt install ./package.deb on Debian, or dnf install ./package.rpm on Fedora. Start labwc-panel-gtk4 from a labwc session. Package installation does not edit your configuration or autostart. See the [project README](../README.md#autostart-and-updates) for the autostart entry. A copy of the default configuration is installed under /usr/share/doc/labwc-panel-gtk4/.
