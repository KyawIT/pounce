# Measurements

Measured on 30 December 2026 with release builds on a PC in normal use: Intel Core i5-9400F (6 cores), 16 GB of memory, NVMe SSD and hard disk, Windows 11 build 26300. One PC only; yours will differ.

## Pounce and Windows Search: the indexes

Ten searches (`chrome`, `windows`, `settings`, `report`, `readme`, `config`, `notepad`, `setup`, `photo` and one that finds nothing) were typed letter by letter, 68 questions a round. Both indexes were asked in turn for up to 20 paths, and the time runs until all of them had arrived.

| | Questions | Median | 95 % | Slowest |
|---|---|---|---|---|
| Pounce, anywhere in the name | 204 | 3.1 ms | 17.1 ms | 22.5 ms |
| Windows Search, start of a word | 204 | 7.5 ms | 300.6 ms | 559.8 ms |
| Windows Search, anywhere in the name | 68 | 220.6 ms | 4,896.7 ms | 5,469.9 ms |

What to keep in mind:

- Windows Search was asked through its official interface (`Search.CollatorDSO`). It has an index for the beginnings of words (`CONTAINS`), which is its fast way. Pounce always finds letters anywhere in the name, which Windows Search can do only slowly (`LIKE`).
- The two do not cover the same files. Pounce knew about 2.5 million names, all files on two NTFS drives. Windows Search covers the places set in its options, by default mainly the user folders. How many files it held here was not counted.
- Neither was asked to sort, and it was not checked whether both returned the same files.
- These times do not include drawing. A comparison of both windows on the screen was tried, but too many rounds failed for a reliable result, so no numbers are given. That part of the script (`-What screen`) is experimental.

## A new file

Ten files were created in the public documents folder, which both cover. Both were asked every few milliseconds until the file appeared.

| | Median | Slowest |
|---|---|---|
| Pounce | 59 ms | 99 ms |
| Windows Search | 215 ms | 1,029 ms |

## Memory

Private memory of all processes, once, after the measurements above.

| | Processes | Memory |
|---|---|---|
| Pounce | 3 | 277 MB |
| Windows Search | 4 | 163 MB |

Most of Pounce's share are the file names, which it keeps in memory.

## From keypress to screen

`pounce.exe bench` types nine searches into the real window and waits until the results have been passed to the screen. Five runs gave medians of 6.9 to 7.4 ms; the slowest keypress of each run took 33.6 to 38.3 ms. The goal is 45 ms. This is Pounce measuring itself, so do not compare it with the tables above.

## Reading file contents

The first pass over 12,220 pictures with the text recognition of Windows took about 29 minutes, including short interruptions. 2,123 of them contained words. The index of 31,237 files takes 72 MB on disk.

## Measuring again

```powershell
.\scripts\compare.ps1 -What index
.\scripts\compare.ps1 -What fresh -Rounds 10
.\scripts\compare.ps1 -What memory
.\target\release\pounce.exe bench times.txt
```

The scripts print times and counts only. Quit Pounce before the last command.
