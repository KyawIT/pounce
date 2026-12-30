# Development

## What you need

- Windows 11
- [Rust](https://rustup.rs) (stable) with the Visual Studio Build Tools, workload "Desktop development with C++"
- [NSIS 3](https://nsis.sourceforge.io) for the installer: `winget install NSIS.NSIS`

## Run

```powershell
git clone https://github.com/KyawIT/pounce.git
cd pounce
cargo build --release --workspace --bins
```

The index service has to be installed once, in a terminal opened with **Run as administrator**:

```powershell
.\target\release\pounce-service.exe install
```

Then start the search window. Quit an installed Pounce first; only one can run at a time.

```powershell
.\target\release\pounce.exe
```

## Test

```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

One test opens a real window on a desktop of its own and is run by itself:

```powershell
cargo test -p pounce -- --ignored --exact tests::space_previews_what_the_arrows_pick
```

## Installer

```powershell
.\scripts\build-installer.ps1
```

This writes `dist\Pounce-Setup.exe`. `scripts\test-installer.ps1` installs, updates and removes it again; it is meant for a clean PC such as the one of the workflow.

## Releases

Every push to `main` that changes more than documentation runs the [workflow](../.github/workflows/release.yml):

1. Clippy and all tests.
2. Build the installer, then install, update and uninstall it on a clean Windows.
3. Publish a release with the installer and its SHA-256 value.

The patch number rises by itself. For a larger step, raise `version` in `app/Cargo.toml`. Pull requests run steps 1 and 2.

## Speed

`pounce.exe bench <file>` types into the real window and writes the times to a file. `scripts\compare.ps1` compares with Windows Search. See [PERFORMANCE.md](PERFORMANCE.md).
