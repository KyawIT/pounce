# Architecture

Pounce is written in Rust and draws its own window with Direct2D. There is no browser engine inside. It consists of four programs, each with only the rights it needs.

| Program | Runs as | Task |
|---|---|---|
| `pounce.exe` | you | The search window: hears the shortcut, draws, ranks the results |
| `pounce-service.exe` | system service | Keeps the names of all files on NTFS drives in memory |
| `pounce-content.exe` | you, idle priority | Reads the contents of your files into an index on disk |
| `pounce-plugin.exe` | you, with almost no rights | Runs one plugin each, without access to files or the network |

## File names

Windows lets only administrators and the system read a drive's file table directly, so a service does that. It reads the whole table when it starts, which takes seconds, and then follows the drive's change journal. A search scans all names in memory on every keypress; nothing is written to disk.

Programs ask the service through a named pipe. The service learns who is asking and returns only names in folders which that user could have opened. The pipe accepts only signed-in users of this PC.

Code: [`src/`](../src)

## File contents

`pounce-content.exe` finds documents, code and pictures on your fixed drives and stores **which words are in which file**, not the texts, in an SQLite full-text index under `%LOCALAPPDATA%\Pounce\Content`. It reads the newest files first, follows changes, and waits while the PC is busy or a game is running.

- Plain text and code are read directly.
- PDF and Office files go through the readers (IFilter) that Windows or Office brings along.
- Pictures and scanned PDFs go through the text recognition built into Windows (`Windows.Media.Ocr`), after all other files.

Skipped: other users' folders, hidden and system files, `AppData`, `Windows`, `Program Files`, folders such as `node_modules`, and files that exist only online.

Code: [`content/`](../content)

## The window

A keypress shows the letter at once and sends the query to worker threads. Slow things such as icons, previews and online answers each have a thread of their own, so none can hold up typing. Answers to an older query are thrown away.

Code: [`app/`](../app)

## Plugins

A plugin is a folder with a `plugin.json` and a `main.js`. The script engine (QuickJS) knows neither files nor network, and its process gives up its rights before it sees the plugin's code. When a plugin wants a page, Pounce fetches it, and only from the hosts that the plugin names. New plugins are off until you switch them on. The [plugin guide](../app/plugins/Read%20me.txt) describes the format.

Code: [`plugin/`](../plugin)

## Where things are stored

| Place | Contents |
|---|---|
| `%APPDATA%\Pounce` | Quick keys, switches, scripts, plugins |
| `%LOCALAPPDATA%\Pounce\Content` | Index of file contents |
| `%LOCALAPPDATA%\Pounce\Clipboard` | Clipboard history, encrypted for your Windows account, only if you turn it on |
| `C:\Program Files\Pounce` | The programs and the log of the service |
