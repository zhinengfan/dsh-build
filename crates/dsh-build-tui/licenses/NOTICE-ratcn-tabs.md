# ratcn TabsWidget

The scope-tab layout in `src/render/sheet/frame.rs` and `src/render/frame/pickers.rs` retains geometry
from the original ratcn 0.1.0 small-mode tab adaptation.

- Repository: https://github.com/kristoferlund/ratcn
- Commit: `e44a6084957e67866f3166a07c68d60ef238a300`
- Path: `crates/ratcn/src/components/tabs.rs`
- License: MIT, Copyright (c) 2026 Kristofer Lund. The full published license is
  in [LICENSE-ratcn](LICENSE-ratcn).

DSH supplies scope, available width, and pointer targets. Narrow cards can
show the active label and retain keyboard navigation. The current tab paint
is supplied by the separately pinned ratcn dependency.
