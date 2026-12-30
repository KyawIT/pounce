# Limitations

## By design

- **File names come from NTFS drives only.** Files on FAT, exFAT, ReFS and network drives are not found by name.
- **Pounce uses more memory than Windows Search**, because all file names stay in memory. See the [measurements](PERFORMANCE.md).
- **The index service needs administrator rights** to be installed. The search window itself runs without them.
- **No automatic updates yet.** Install a new version over the old one; your settings are kept.
- **The installer is not code signed**, so Windows SmartScreen may warn about it.

## Text in pictures

- Recognition depends on the languages installed in Windows. Without one, pictures are skipped and the tray menu says so.
- WebP needs Microsoft's WebP extension and HEIC the HEIF extension. Files that Windows cannot decode are left out and tried again later.
- Pictures that lie sideways are read correctly only if the camera saved their rotation.
- Skipped: icons up to 128 pixels, pictures over 100 MB or 150 megapixels, and pages of scans after the 100th.

## Languages

The interface is in German when Windows is, and otherwise in English.

## Not verified

| Area | What was checked instead |
|---|---|
| HEIC pictures | Nothing; none were at hand |
| WebP with a working decoder | Only that files without a decoder are left out |
| A PC without any recognition language | Tests of the detection |
| Windows on Arm and Windows 10 | Nothing |
