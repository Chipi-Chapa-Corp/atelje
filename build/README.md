# Distributables

`.github/workflows/build.yml` builds Windows x64 and Linux x64 artifacts on pushes to `main`, pull requests, and manual runs. Pushing a `v*` tag matching `Cargo.toml` and `build/com.chipichapa.Atelje.metainfo.xml` also deploys the Flatpak update repository to GitHub Pages and publishes the GitHub Release.

## Linux (Flatpak)

Install `flatpak`, `flatpak-builder`, `ostree`, Rust/Cargo, and the Freedesktop 25.08 SDK refs:

```sh
flatpak install flathub org.freedesktop.Platform//25.08 \
  org.freedesktop.Sdk//25.08 org.freedesktop.Sdk.Extension.rust-stable//25.08
./scripts/package-flatpak.sh
./scripts/package-flatpak-repository.sh
```

For fast local iteration with a persistent build cache:

```sh
ATELJE_FLATPAK_FAST=1 ATELJE_FLATPAK_STATE_DIR=.flatpak-builder ./scripts/package-flatpak.sh
flatpak run com.chipichapa.Atelje
```

Install with automatic updates from the hosted repository:

```sh
flatpak remote-add --user --if-not-exists atelje https://github.com/Chipi-Chapa-Corp/atelje/releases/latest/download/atelje.flatpakrepo
flatpak install --user atelje com.chipichapa.Atelje
```

## Windows (NSIS)

With Rust (MSVC), Python 3, and NSIS installed:

```powershell
./scripts/package-windows.ps1
```

This produces `dist/atelje-windows-x64-setup.exe`.
