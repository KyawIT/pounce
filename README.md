# Pounce: Press Ctrl twice. Type. Found.

<p align="center">
  <img src="docs/images/banner.png" alt="Pounce: apps, files and the text inside them, for Windows 11" width="100%">
</p>

<p align="center">
  <a href="https://github.com/KyawIT/pounce/actions/workflows/release.yml"><img src="https://github.com/KyawIT/pounce/actions/workflows/release.yml/badge.svg?branch=main" alt="Build status"></a>
  <a href="https://github.com/KyawIT/pounce/releases/latest"><img src="https://img.shields.io/github/v/release/KyawIT/pounce?label=release" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2011-0078D4" alt="Platform: Windows 11">
  <img src="https://img.shields.io/badge/built%20with-Rust-B7410E" alt="Built with Rust">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-green" alt="License: MIT"></a>
</p>

Pounce is an open-source search window for Windows 11, like Spotlight on a Mac. Press **Ctrl** twice, type a few letters, and open apps, settings and files. It also finds words **inside** documents, pictures and scans.

**Your files stay yours.** Pounce needs no account and sends no usage statistics. Its indexes stay on your PC. Online results, such as weather or web suggestions, are off until you switch them on one by one.

[Download](https://github.com/KyawIT/pounce/releases/latest) · [Measurements](docs/PERFORMANCE.md) · [Architecture](docs/ARCHITECTURE.md) · [Limitations](docs/LIMITATIONS.md) · [Development](docs/DEVELOPMENT.md) · [Report a problem](https://github.com/KyawIT/pounce/issues)

![Searching for "brindlewick" lists a folder and four files](docs/images/files.png)

## Install

1. **[Download Pounce-Setup.exe](https://github.com/KyawIT/pounce/releases/latest/download/Pounce-Setup.exe)** and open it.
2. Confirm the administrator prompt. It is needed once, for the service that reads the list of file names.
3. Press **Ctrl** twice.

The installer is not code signed, so Windows may show "Windows protected your PC". Choose **More info**, then **Run anyway**. To check your download first, compare its SHA-256 value with the one on the [release page](https://github.com/KyawIT/pounce/releases/latest):

```powershell
Get-FileHash "$HOME\Downloads\Pounce-Setup.exe"
```

**Update:** install the new version over the old one. **Remove:** Settings > Apps > Installed apps > Pounce.

## Quick start

| Press | To |
|---|---|
| **Ctrl** twice, or **Alt+Space** | Open or close Pounce |
| **Enter** | Open the result; **Ctrl+Enter** shows a file in its folder |
| **↓**, then **Space** | Preview a file without opening it |
| **/** | Filter by kind or time, such as `/pdf` or `/last week` |
| **Tab** | Search only in the selected folder |
| **Ctrl+1** to **Ctrl+4** | Apps, files, actions, clipboard history |
| **Ctrl+K** | Give the selected result a quick key |

File names are ready within seconds. Reading the contents of your files takes longer the first time and pauses while the PC is busy. The tray icon shows how many files are left, and lets you switch this off.

## Features

- **Everything by name.** All files on your NTFS drives, not only those in your user folder.
- **Text inside files.** Documents, code, PDF and Office files, plus pictures and scanned PDFs through the text recognition built into Windows.
- **Preview.** Pictures, PDF pages, text and folders, with the space bar.
- **Answers.** Calculations, units and percentages: `20% of 80`, `5 ft 3 in to cm`.
- **Actions.** Volume, dark mode, Wi-Fi, lock, sleep, closing apps, and your own scripts.
- **Clipboard history.** Off until you choose how long to keep it, then encrypted for your Windows account.
- **Plugins.** Small scripts without access to your files. [Write your own](app/plugins/Read%20me.txt).
- **English and German**, following the language of Windows.

| Words in a picture | Preview |
|---|---|
| ![Three words find the pictures and the PDF that contain them](docs/images/contents.png) | ![Preview of the picture](docs/images/preview.png) |

| Actions |
|---|
| ![A list of actions such as volume, dark mode, Wi-Fi and lock](docs/images/actions.png) |

## Pounce and Windows Search

Measured on one PC on 30 December 2026: both were asked for the same file names, letter by letter, and returned up to 20 results. Smaller is better.

| | Pounce | Windows Search |
|---|---|---|
| Answer from the index, median | **3.1 ms** | 7.5 ms |
| Answer from the index, 95 % are faster than | **17 ms** | 301 ms |
| Slowest answer | **23 ms** | 560 ms |
| Finding letters in the middle of a word, median | **3.1 ms** | 221 ms |
| New file can be found after, median | **59 ms** | 215 ms |
| Memory of all processes | 277 MB | **163 MB** |

Pounce keeps the names of all files in memory, about 2.5 million on this PC, which is why it is fast and needs more memory. These are times of the indexes, not of the windows. In its own benchmark, Pounce shows results a median of 7 ms after a keypress. The [measurements](docs/PERFORMANCE.md) explain the method and its limits, and `scripts\compare.ps1` repeats them on your PC.

## How it fits together

- The **search window** is drawn with Direct2D and runs without administrator rights.
- The **index service** reads the file table of each drive and follows its changes. It returns only names you are allowed to see.
- The **content indexer** works at idle priority and stores which words are in which file, not the texts.

The [architecture](docs/ARCHITECTURE.md) explains the design.

## Build from source

Install the tools described in the [development guide](docs/DEVELOPMENT.md), then run:

```powershell
git clone https://github.com/KyawIT/pounce.git
cd pounce
.\scripts\build-installer.ps1
```

## License

[MIT](LICENSE). Pounce contains work of others, listed in the [third-party notices](THIRD-PARTY-NOTICES.md).
