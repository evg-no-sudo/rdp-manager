# RC10 file clipboard test report

[Русский](CLIPBOARD.md)

## 1. RC9 limits

Rust and C accepted 4,096 items, 1 MiB of paths and 8,192 progress ranges. Rust rejected files of 2 GiB and above. GTK could read just the first part of a URI list. Looking up siblings became expensive in large directories.

## 2. Changes

The shared limits in `native/clipboard_limits.h` allow 16,384 items including directories, 16 MiB of paths and 32,768 progress ranges. Oversized selections fail as a whole. Paths can be up to 64 levels deep and 259 UTF-16 units long. We check arithmetic overflow and representable offsets without imposing an aggregate byte quota.

Each session negotiates CB_HUGE_FILE_SUPPORT_ENABLED. The client calls cliprdr_serialize_file_list_ex and uses both halves of file sizes and read offsets. Use drive redirection for files of 2 GiB and above if the server lacks support.

GTK reads the list in chunks and prepares it in the background. FUSE indexes names per directory. Copying advertises metadata. File reads, including thumbnail requests, trigger data transfer. The sender handles up to eight jobs at once with blocks up to 1 MiB. Keep the source session open when copying between tabs.

The client checks path components, file types, Windows names and duplicates. It verifies device, inode, size, mtime and ctime before and after each read. Replacing the clipboard invalidates old requests. Copy files again after reconnecting.

Hover over the outgoing progress bar on the tab to see item count, bytes, percentage and average speed. You can cancel sending. Your file manager tracks incoming copies.

## 3. Tests performed

- The default suite passed 59 tests with 11 ignored by default. Separate checks covered integration, formatting, Clippy, native C, EGFX, input, clipboard text and 20 rounds of 15 sessions.
- Checked every file in the table, 16,384 individual entries and rejection of one extra entry, a 100 × 100 tree, empty files and folders, spaces, Unicode, long paths, identical names in different folders, links, malformed descriptors, source changes and clipboard replacement. Tested legacy refusal, cancellation, connection loss, session shutdown via Control, process exit and FUSE detachment, and an 8 MiB relay between two sessions.
- Copied a full 10 GiB through a local FreeRDP test server, CLIPRDR and FUSE. The reader consumed the entire sparse source and wrote 10,737,418,240 bytes to a regular file. Both SHA-256 hashes matched.
- Tested the LuRDP file module from the test checkout with a simulated local agent. Verified 10,000 files in each direction. For 1 and 100 MiB and 1, 2, 4, 5 and 10 GiB files this test checked markers only.
- Windows 11 and Debian 12 xrdp VMs handled 8 MiB transfers with a redirected drive for the return path. A 2 MiB xrdp → FUSE → Windows Explorer relay passed SHA-256 verification. Both VMs handled five resolution changes from 720p to 4K. Separate GTK tests ran on Xvfb and Weston.

### LuRDP 137 and Nemo

We ran the RC10 AppImage with `--appimage-extract-and-run` on Linux Mint 27 in an isolated X11 session with Nemo 6.8.7. The KVM guest ran Ubuntu 24.04, Cinnamon 6.0.4, Nemo 6.0.2 and LuRDP 0.1.0-137 in seat0 mode. We used Ctrl+C and Ctrl+V in Nemo without a redirected drive.

The sparse source contained 256 random bytes per MiB and a marker at the end. Both copies were fully allocated files of 10,737,418,240 bytes. The source, VM copy and returned copy shared this SHA-256 hash.

`df1c73f21fe0f1ea67ec5f6fceed74893f2d704910a7eee2e9d3c975a6f5b76f`

| Direction | Time | Mean throughput |
|---|---:|---:|
| Mint → LuRDP | 49.3 s | 207.8 MiB/s |
| LuRDP → Mint | 115.6 s | 88.5 MiB/s |

Times are estimates from destination birth time and final metadata change, excluding hashing. This was one run over a local virtual bridge. The tab showed outgoing progress and a cancel button. Nemo showed progress in both directions.

## 4. Remaining gaps

Transfers of 10 GiB over Windows, KRdp and WAN, physical GPUs, audio and tokens still need testing. Programmatic session control does not cover every tab interaction. We verified frame dimensions only, without measuring physical DPI or frame rate. Crash cleanup was tested with standard mounts under /tmp. Other FUSE versions and custom TMPDIR settings need coverage.

Progress tracks unique bytes served. It cannot confirm remote disk writes or infer completion for empty folders and zero-byte files.

## 5. Performance

Loopback with 8-byte files and one additional root directory. The first time includes preparation through FUSE publication. The second includes reading and comparing all contents. Source creation is excluded.

| Files | Offer, ms | Total, ms |
|---:|---:|---:|
|1|0.53|0.88|
|100|1.17|12.80|
|4096|42.47|511.02|
|4097|42.97|522.58|
|10000|160.43|1278.05|
|16383|411.55|2251.72|

10 GiB SHA-256 `09bb4b312723eb76580bb9fe0abe856259a2eb161ab62352051dec0329f338a7`

10,000 files generated 10,000 data requests and zero size requests. Adding 5 ms per request increased the 100-file time from 12.8 to 530 ms. The full 10 GiB transfer took 32.23 s (318 MiB/s, 128 KiB blocks), or 42 s with verification. These are local results.

Sampling /proc every 25 ms gave maximum observed client RSS and open descriptors of 105,620 KiB and 38 for 10,000 files, 124,788 KiB and 39 for 16,384 items, and 76,332 KiB and 41 for 10 GiB. Aggregate CPU time including setup and verification was 1.96, 3.27 and 74.19 s respectively. Separate GTK preparation of 10,000 entries took 25.4 ms on X11 and 24.3 ms on Wayland. A 5 ms main loop timer ticked five and four times respectively.

## 6. Packages and reproduction

The local ChatGPT workspace folder `releases/rdp-manager-1.0.0-rc.10/` contains Debian 12/13 and Ubuntu 24.04/26.04 DEBs, an x86_64 AppImage and SHA256SUMS. Package checks covered APT simulations and startup with --help. Tests require the project's patched FreeRDP, FUSE and over 10 GiB free in /tmp for the full copy.

## 7. Next steps

Benchmark bounded parallel reads under latency, measure frame rates during transfers and compare both Windows RDS ↔ xrdp directions without prefetching.

### Commands and references

```sh
RDP_MANAGER_TEST_FILES=1,100,4096,4097,10000,16383,tree,markers,change,cancel,relay sh scripts/test-clipboard-files.sh
RDP_MANAGER_TEST_LEGACY=1 RDP_MANAGER_TEST_FILES=legacy sh scripts/test-clipboard-files.sh
for scenario in disconnect close crash full; do
    RDP_MANAGER_TEST_FILES="$scenario" sh scripts/test-clipboard-files.sh || exit 1
done
```

[MS-RDPECLIP capabilities](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpeclip/7718c8c9-798d-4788-bb75-64afdc913869) · [File contents request](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpeclip/3570c2e4-cdd7-4460-8a7e-1a4595f5ebdc) · [Microsoft KB](https://learn.microsoft.com/en-us/troubleshoot/windows-server/remote/copying-2-gb-file-by-clipboard-redirection-fails)
