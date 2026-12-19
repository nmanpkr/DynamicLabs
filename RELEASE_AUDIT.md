# Open-source release audit

Reviewed 26 October 2026; privacy scan and dependency records refreshed
16 December 2026. Scope: this Rust repository, original documentation,
and the app-rendered icon. This is a technical license/provenance audit, not a
legal opinion or a warranty of noninfringement.

## Prepared

- A separate Git repository on `main`, with standard Cargo layout, portable
  Windows helpers and a Windows CI workflow.
- MIT OR Apache-2.0 grant for original project material; both complete license
  texts are present. Copyright holder: Dynamics Lab contributors.
- Mathematical credits and a dedicated disclosure of Claude/Codex assistance.
- Rust-only scope: Python research, reference repositories, personal audio,
  CoolPic artwork, old captures, build outputs, and exports remain outside Git.
- Exact locked dependency inventory: 386 registry packages. The Windows target
  graph has 208 registry packages, including build/development dependencies.
- License/notice evidence collected for 380 packages: 320 from cached crate
  sources, 60 with additional files from their exact upstream Git revisions
  (eight of these copied from a sibling crate of the same recorded revision).
  The inventory records hashes and upstream URLs. The collector labels upstream
  files `COLLECTED_UPSTREAM_REVIEW_REQUIRED`; that deliberately does not certify
  legal sufficiency or resolve ambiguous provenance automatically.
- All 208 Windows dependencies have collected notice evidence. Full font
  licenses are included, including the additional Ubuntu, OFL and Vera terms.
- No strong-copyleft dependency option is selected for the Windows Rust app.
  Dual-license alternatives and AND conditions are explained in the notices.
- Runtime paths use per-user data rather than the build machine's source tree.
- A limited pattern scan found no AWS access-key IDs, GitHub token strings,
  OpenAI-style key strings, or private-key headers in candidate project files.
  This is not an exhaustive secret or vulnerability scan. The scan was
  repeated on the staged files before the first source commit on 16 December 2026.

## Checks before public source publication

1. The maintainer must confirm authority to license all original contributions
   under both licenses, including any employer, contractor, collaborator, or
   previously copied/adapted implementation. Static scanning and AI disclosure
   cannot establish historical ownership. Credits are not permission to copy.
2. Review the final Git candidate file list and upstream notice bundle. In
   particular, exact-revision upstream files have provenance but automated
   collection alone does not prove every copyright/NOTICE obligation is met.
3. Inspect documentation for private information and confirm that any examples,
   presets, formulas, or shader fragments adapted from others are identified.
   No complete historical prompt/output or source-copying audit was possible.

The source was published on 16 December 2026. These provenance checks are not
claimed complete.

## Additional checks before binary releases

- Include LICENSE, LICENSE-MIT, LICENSE-APACHE, THIRD_PARTY_NOTICES.md,
  CREDITS.md, AI_DISCLOSURE.md, and the complete LICENSES directory in the
  downloadable archive/installer. Keep original upstream attribution intact.
- Six locked packages outside the audited Windows MSVC graph lack a collected complete license text:
  `dispatch 0.2.0` (MIT), `oboe 0.6.1` and `oboe-sys 0.6.1` (Apache-2.0),
  `r-efi 6.0.0` (MIT OR Apache-2.0 OR LGPL-2.1-or-later), and
  `winapi-i686-pc-windows-gnu 0.4.0` and `winapi-x86_64-pc-windows-gnu 0.4.0`
  (MIT/Apache-2.0). Resolve notices before distributing targets using
  them. Some Apple bindings also include upstream discussion of SDK-derived
  licensing in their LICENSE.md; review that before macOS distribution.
- FFmpeg is external and not bundled. If that changes, audit the exact FFmpeg
  build and codecs separately. No rights are granted to user-supplied songs.
- Run an up-to-date RustSec advisory audit (`cargo audit`) and a clean-machine
  build/install smoke test. No advisory database scan was run in this audit.
- CI has been configured but not executed on GitHub. Linux/macOS compilation
  and their release obligations are not validated here.
- LAN rendering uses UDP discovery and a TCP join code, without TLS. Networking
  defaults off. Treat it as a trusted-LAN feature; do not expose it directly to
  the Internet. This audit is not a network protocol security assessment.

### Windows x64 download, 18 December 2026

- `package.bat` links the C runtime statically, remaps local build paths and
  copies every file listed in the first item above. A pattern scan of the exe found no
  local user name, workstation path or key strings.
- All 386 locked packages were looked up in the OSV database, which includes
  RustSec. Four advisories matched. `rustix 1.1.5` (RUSTSEC-2026-0486) is not in the
  Windows graph. For `serde_json 1.0.154`, RUSTSEC-2026-0649 and -0650 need the
  `raw_value` feature, which the Windows build does not enable, and -0659 needs a
  map with `bool` keys, which the project code does not use. Upgrade serde_json
  to 1.0.157 or later with its license record at the next dependency refresh.
- The packaged exe opened, rendered and closed on the build machine with only the
  Windows folders on PATH and an empty data folder. It has not been tested on a
  second, clean machine, and it is not code-signed.

### Linux x64 download (experimental), 19 December 2026

- Enabling the X11 and Wayland backends for Linux added 15 packages to Cargo.lock
  (401 in total) and changed no existing version. The packages and features that
  `cargo tree` reports for Windows are identical before and after. The counts of
  386 and 380 packages above describe the lock file before this change.
- License files were collected for all 15. The 226 packages in
  linux-dependencies.json all have collected evidence, and no GPL or LGPL option
  is selected. The archive links dynamically to the system's glibc and ALSA.
- All 401 packages were looked up in the OSV database. The same four advisories
  matched. `rustix 1.1.5` (RUSTSEC-2026-0486) is in the Linux graph, but the affected
  extended-attribute functions are not called by this project or by any package
  in that graph. Upgrade to 1.1.6 or later at the next dependency refresh.
- `package.sh` remaps local build paths and refuses to package a program that
  contains the builder's home or source folder.

## Local validation

On 16 December 2026 the locked Windows release build passed again and the test
suite gave **236 passed, 0 failed, 37 ignored**. The results below are from
the original 26 October audit.

The final migrated Windows release build passed with the locked dependencies.
The test suite passed: **176 passed, 0 failed, 29 ignored**. Tests use an
isolated temporary data folder rather than real user preferences. All recorded
license-evidence hashes matched, and no Windows dependency lacked collected
evidence. `cargo package --list --allow-dirty --locked --offline` also passed;
its file list excluded research, personal media and generated output.
Historical feature-specific evidence is in docs/VALIDATION.md.
The local build uses an existing Cargo cache outside the
public repository; it does not distribute that cache or a Python runtime.

To refresh the dependency graph using Cargo:

```
cargo fetch --locked
cargo metadata --locked --filter-platform x86_64-pc-windows-msvc --format-version 1
```

Set CARGO_HOME if the local Cargo cache is nonstandard. Whenever Cargo.lock
changes, compare this graph with the saved inventory and update the license
bundle from the exact crate sources or upstream revisions. Preserve source
URLs and SHA-256 hashes. No Python tooling is included or required.

## Governing references

- [Apache License 2.0, especially redistribution section 4](https://www.apache.org/licenses/LICENSE-2.0)
- [SPDX license expressions and OR choices](https://spdx.github.io/spdx-spec/v2.2.2/SPDX-license-expressions/)
- [FFmpeg license and build-configuration considerations](https://ffmpeg.org/legal.html)

Project dual licensing never overrides a third party's copyright, font terms,
NOTICE requirements, patents, or other applicable rights.
