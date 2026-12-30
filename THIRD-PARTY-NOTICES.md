# Third-party notices

## WinRust

`src/ntfs.rs` and `src/volume.rs` are adapted from the file table reader in
WinRust (https://github.com/HuhDept/WinRust, commit 908345306d8080e9c132ffee032c79c07e652a89,
files `common/src/mft.rs`, `mft_read.rs` and `mft_runs.rs`).
WinRust is licensed under MIT or Apache-2.0; it is used here under the MIT licence:

    MIT License

    Copyright (c) 2026 Lemxy

    Permission is hereby granted, free of charge, to any person obtaining a copy
    of this software and associated documentation files (the "Software"), to deal
    in the Software without restriction, including without limitation the rights
    to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
    copies of the Software, and to permit persons to whom the Software is
    furnished to do so, subject to the following conditions:

    The above copyright notice and this permission notice shall be included in all
    copies or substantial portions of the Software.

    THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
    IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
    FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
    AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
    LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
    OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
    SOFTWARE.

## Libraries

These are part of the programs. Those offered under several licences are used under the MIT licence, whose text is above.

| Library | Licence | Copyright |
|---|---|---|
| bitflags | MIT | (c) 2014 The Rust Project Developers |
| equivalent | MIT | (c) 2016-2023 |
| fallible-iterator | MIT | (c) 2015 The rust-openssl-verify Developers |
| fallible-streaming-iterator | MIT | (c) 2016 The fallible-streaming-iterator Developers |
| foldhash | Zlib | (c) 2024 Orson Peters |
| hashbrown | MIT | (c) 2016 Amanieu d'Antras |
| allocator-api2, hashlink, itoa, serde, serde_core, serde_json, zmij | MIT | their authors |
| libsqlite3-sys, rusqlite | MIT | (c) 2014 The rusqlite developers |
| memchr | MIT | (c) 2015 Andrew Gallant |
| QuickJS | MIT | (c) 2017-2026 Fabrice Bellard, (c) 2017-2025 Charlie Gordon, (c) 2023-2026 Ben Noordhuis, (c) 2023-2026 Saúl Ibarra Corretgé |
| rquickjs, rquickjs-core, rquickjs-sys | MIT | (c) 2020 Mees Delzenne, (c) 2025 Rquickjs Contributors |
| smallvec | MIT | (c) 2018 The Servo Project Developers |
| SQLite | public domain | |
| windows, windows-sys and the other windows-* crates | MIT | (c) Microsoft Corporation |

### foldhash

    Copyright (c) 2024 Orson Peters

    This software is provided 'as-is', without any express or implied warranty. In
    no event will the authors be held liable for any damages arising from the use of
    this software.

    Permission is granted to anyone to use this software for any purpose, including
    commercial applications, and to alter it and redistribute it freely, subject to
    the following restrictions:

    1. The origin of this software must not be misrepresented; you must not claim
        that you wrote the original software. If you use this software in a product,
        an acknowledgment in the product documentation would be appreciated but is
        not required.

    2. Altered source versions must be plainly marked as such, and must not be
        misrepresented as being the original software.

    3. This notice may not be removed or altered from any source distribution.