# First-party terminal provenance

The local terminal is based on the published [`ratatui-core 0.1.2`](https://docs.rs/crate/ratatui-core/0.1.2/source/src/terminal.rs) crate used by Ratatui 0.30.2. The Cargo archive SHA-256 is `cbb175c433c8e28a809d1f5773a2ae96e68c0ce40db865cbab1020bf33ae479c`. Its `.cargo_vcs_info.json` records `e665c36cb14752a61cd777fbd06dbef8474f2add` at `ratatui-core/`. The original file paths and hashes are in [`ratatui-core-0.1.2-upstream.sha256`](ratatui-core-0.1.2-upstream.sha256).

## Replay

Run from `crates/dsh-build-tui`. Pass the root of the unpacked registry crate to the script.

```sh
provenance/refresh-terminal.sh /path/to/ratatui-core-0.1.2 --check
provenance/refresh-terminal.sh /path/to/ratatui-core-0.1.2
```

The refresh verifies the original file hashes first. [`prepare-terminal.py`](prepare-terminal.py) extracts the production Rust, retaining ordinary implementation comments. It drops upstream Rustdoc and test modules and keeps each upstream file separate. The module entry `src/terminal.rs` becomes `src/terminal/terminal.rs` in dsh-build. The seven included submodules retain their filenames inside `src/terminal/terminal/`. The upstream `Viewport`, `TerminalOptions`, and `CompletedFrame` come from the Ratatui dependency. dsh-build keeps its existing safe `src/terminal/frame.rs`.

The refresh applies [the reviewed patch](ratatui-core-0.1.2-terminal.patch) to that extracted tree, verifies [each output hash](terminal-output.sha256), and installs the files only after all outputs pass. `--check` compares those files to the working tree. The patch also carries the local module entry and batching backend so they follow the same installation and verification path. The local Frame, synchronized output, and Kitty protocol code remain separate. The previous 0.29 patch remains available at the stage 1 commit `dc91022a30d964c0ec82c3647110b72a78b8721d`.

## Reviewed differences

| Delta | Implementation |
| --- | --- |
| D01 | Local imports, existing public terminal API and drop-time cursor recovery. The local module uses the upstream public types. Deprecated aliases and upstream buffer-application entry points are outside the local API. |
| D02 | `buffers.rs::get_frame` constructs the existing local `Frame` directly. `render.rs` extracts its requested cursor position and retains the order of drawing, positioning the cursor, swapping buffers, and flushing output. |
| D03 | Resizing a full-height inline viewport still matches the screen dimensions. This is the product's Fullscreen path. |
| D04 | A shorter inline viewport keeps its bottom anchor during resize. The clear starts at the new live viewport origin and preserves committed rows above it. The local clear path also preserves the previous cursor and clear command sequence, with no extra DSR query. |
| D05 | Grow and shrink compare the actual viewport height. Shrink retains the bottom edge. Growth scrolls overflow into native scrollback on the default path, using the local batching backend. The explicit scrolling-regions insertion path is retained. Its diff rectangle height is the number of lines, independent of the destination row. |
| D06 | The renderer can still read the viewport and screen geometry and reposition the viewport and both buffers together. |
| D07 | The upstream `Buffer::diff_iter` computes coordinates from `usize` indices and implements cell skip, Unicode width and trailing-cell rules. The old local `diff_large` is gone. The terminal tests retain the 67,200-cell coordinate case, wide-glyph and no-change checks, and verify a styled wide cell being replaced alongside a skipped cell and requested cursor. |

Ratatui 0.30 makes `Backend::Error` and `clear_region` explicit. Production output keeps `io::Error` at the writer boundary. The headless size adapter propagates its inner backend error type. The default renderer still has scrolling-regions disabled.
