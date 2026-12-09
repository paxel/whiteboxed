# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.7.0]

### Fixed
- The AI's export_docs writes SVG and PNG images only as the project's export settings say, like File > Export… ([wbx-1010](https://github.com/paxel/whiteboxed/issues/25)).
- Exported SVGs name fallback fonts after Ubuntu, and the legend leaves room for them, so its labels no longer run into their texts in a browser without Ubuntu ([wbx-1011](https://github.com/paxel/whiteboxed/issues/26)).
### Security
- Updated serde_json to 1.0.157 for unvalidated RawValue deserialization (RUSTSEC-2026-0649), a stack overflow on untrusted input (RUSTSEC-2026-0650) and non-UTF-8 error messages from `bool` map keys (RUSTSEC-2026-0659).

### Internal
- egui, eframe and epaint_default_fonts 0.35 → 0.37.0, egui_kittest 0.35 → 0.37.0, resvg and usvg 0.48.1 → 0.50.0, rfd 0.17.2 → 0.18.0, base64 0.22 → 0.23.1, skrifa 0.44 → 0.50.0 ([wbx-1008](https://github.com/paxel/whiteboxed/issues/22)).
- wgpu 29 → 30.0.2, rmcp 3.11 → 3.12.0, vello 0.0.9 → 0.2.0, pollster → 1.0.3 and the other indirect crates to their newest compatible releases; the fuzz crate's lockfile likewise ([wbx-1008](https://github.com/paxel/whiteboxed/issues/22)).
- Workflow actions: ossf/scorecard-action v2.5.0 → v2.6.0, github/codeql-action v4.39.3 → v4.39.5 ([wbx-1008](https://github.com/paxel/whiteboxed/issues/22)).

---

Historical changes have been moved to [OLDER_CHANGES.md](OLDER_CHANGES.md).
