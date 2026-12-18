# U4 Planner Parity (`moss_usenet::plan`)

Parity inventory comparing InfiniDysk's old planner (`infinidysk/crates/queue/src/import.rs`,
`import/inspect.rs`, and `names.rs` at `ec0ec457`) with the in-house `moss_usenet::plan` module.

## Summary

`moss_usenet::plan` preserves every planning behaviour moss uses (PAR2 name recovery, name scoring
and deobfuscation, exact yEnc segment layouts with repost `alternates`, split `.001` assembly,
stored RAR4/RAR5/7z and nested archive mapping, sample/blocked filtering, STAT sampling/full checks,
container signature verification, `Progress` step reporting, and the release PAR2/file record) while
replacing InfiniDysk-specific storage/SQLite types (`FileMeta`, `Omitted`, `Par2Proof`, `Inspector`,
`Verifier`) with `Source` JSON, `ImportPlan`, and `PlanError`.

## Behaviour Matrix

### 1. First-article probing and yEnc metadata
- **First-segment probes (`Step::Headers`)**: **Kept** (concurrent fetch with `CONCURRENCY = 16`,
  `begin = Some(0)`).
- **Repost `alternates` failover**: **Added** (on `NotFound` or unusable/corrupt yEnc, tries
  `nzb::Segment::alternates` in order and caches decoded bodies under the primary id in `Cache`).
- **yEnc `name=` extraction**: **Added** (`Body::name` parsed from `=ybegin ... name=...` so yEnc
  filenames participate in name scoring).

### 2. PAR2 index reading and filename recovery (`Step::Par2`)
- **PAR2 packet discovery and limits**: **Kept** (detect `PAR2\0PKT`, prefer index `.par2` over
  `.vol*` recovery volumes, bound reads at `32 MiB` / `64` articles per file and `128 MiB` / `256`
  articles total, stop at `reached_recovery()`, deduplicate `moss_par2::File` descriptions across
  copies).
- **16 KiB MD5 prefix assembly**: **Kept and improved** (uses segment 0 when it holds >= 16 KiB or
  the whole file; when PAR2 packets exist and segment 0 is smaller than 16 KiB, reads subsequent
  prefix segments up to 16 KiB instead of skipping PAR2 matching).
- **95–100% size guard**: **Kept with fix** (accepts a PAR2 match only when `f.length` is within
  `95–100%` of the **decoded yEnc file size** `first.file_size`, rather than InfiniDysk's sum of
  encoded NZB segment bytes `file.bytes()`, preventing false rejections on small-article posts where
  yEnc overhead exceeds 5%).
- **`Par2Proof` / `Omitted` repair proofs**: **Dropped**. *Reason*: moss has no `Omitted` article
  storage; moss tracks PAR2 sets via `ImportPlan::release` (`UsenetReleases`) and repairs missing
  articles locally via `Client::set_repairs` (`RepairLookup`) keyed by message-id.

### 3. Name classification, scoring, and deobfuscation (`names.rs`)
- **File classification (`classify`)**: **Kept** (`.par2`, `.partNN.rar` / `.rar` / `.r00`..`.z99`,
  `.7z` / `.7z.001`, split video `.mkv.001`, `Plain`, plus archive magic detection on `Plain` files
  for RAR4/RAR5 and extended to `Format::SevenZip`).
- **Candidate name scoring (`PAR2 > subject > yEnc`)**: **Kept and refined** (scores across PAR2
  match, NZB subject, and yEnc `name=`: video types win over non-video, known file extensions win
  over untyped names, readable stems beat obfuscated stems, and ties break `PAR2 > Subject > yEnc`).
- **Blocklist (`is_blocked`, globs)**: **Kept** (`.par2`, `.nfo`, `.sfv`, `.srr`, `.srs`, `.exe`,
  `.scr`, `.bat`, `.cmd`, `.com`, `.lnk`, `.url`, `.vbs`, `.ps1`, `*.unpack.*`, `*unpack.mkv`, plus
  `Rules::blocklist`).
- **Sanitization (`sanitize`)**: **Kept** (Linux/Windows-prohibited characters replaced, Windows
  device names prefixed with `_`, trailing dots/spaces trimmed, `MAX_NAME = 230` byte cap).
- **Deobfuscation and duplicate numbering**: **Kept** (obfuscated videos and matching-stem sidecars
  such as `.en.srt` take the nearest readable ancestor folder or fall back to sanitized `release`;
  case-insensitive collisions get ` (2)`, ` (3)`, ...).
- **NZB filename password parsing (`job_name`, `password`, `without_password`)**: **Kept** since U9
  (`crates/usenet/src/password.rs`): the `{{pw}}` of the file name and the `<meta type="password">`
  of the NZB are tried in turn.

### 4. Segment layouts (`Step::Layouts`)
- **Fast uniform layout + `measure` fallback**: **Kept** (uses first + last yEnc headers when
  uniform, handles disproved `=ybegin size=` on archives/PAR2-matched files, falls back to
  measuring all segments with `begin` checks and duplicate-segment dropping).
- **`alternates` preservation**: **Added** (every `layout::Segment` carries `nzb::Segment::alternates`).
- **Missing non-media sidecar tolerance**: **Kept** (drops missing non-media `Plain` files while
  recording `dropped_missing` so an obfuscated missing release still fails as missing articles if no
  playable files remain).

### 5. Split files and archives (`Step::Archives`)
- **Split video sets (`.001`, `.002`, ...)**: **Kept and tightened** (concatenated via
  `Layout::concat` into `Source::Plain { layout }`, preserving each part's `begin` offset; now also
  rejects non-contiguous split numbers such as `.001` + `.003` with `PlanError::Refused`).
- **RAR4 / RAR5 (single & multi-volume)**: **Kept** (scanned via `moss_usenet::archive::rar::Scanner`
  through `SegmentReader` with `ReaderOpts::probe()` + `Cache`, sorted by volume number when present,
  split members assembled across volumes, incomplete non-media sidecars dropped, stored members
  mapped onto compacted `Source::Member { volumes, member }`).
- **7z (single & `.7z.001` split)**: **Kept** (scanned via `moss_usenet::archive::sevenzip::Reader`
  through `SegmentReader` / `MemberReader` with `ReaderOpts::probe()`, checked for contiguous volume
  numbers, stored members mapped onto compacted `Source::Member { volumes, member }`).
- **Nested archives (`expand`)**: **Kept** (expands unencrypted stored RAR/7z inside outer stored
  archives up to `NESTED_DEPTH = 3`, mapping member spans back onto the outer volume `Layout`s).
- **Compressed archive members**: **Kept as refusal** (`PlanError::Refused` with clear reason,
  `Cause::Compressed`). A job that downloads to disk then fetches the post as it is and unpacks it
  (U5: `crates/usenet/src/unpack/`, `crates/download/src/engine_usenet/unpack.rs`); it does the same
  for a damaged post with PAR2 files (`Cause::Damaged`).
- **Encrypted / password-protected archives and KDF derivation (`DERIVATIONS`, `StopOnDrop`)**:
  **Kept** since U9 (`plan/keys.rs`): each password's key is derived once per archive salt, off the
  runtime, with a bound on the hash rounds of one plan. A missing or wrong password is a refusal
  (`Cause::Password`). The key goes into `Member::crypt`.

### 6. Filtering, inner NZBs, and playable checks
- **Sample filtering (`filter_entries`)**: **Kept** (drops videos in `sample`/`samples` directories
  and `is_sample` videos smaller than 1/5 of the largest video).
- **Inner NZB posts**: **Changed to refusal** (`PlanError::Refused("the post holds only another NZB")`).
  *Reason*: moss's `engine_usenet.rs` already refuses inner-NZB-only posts rather than recursively
  enqueuing them.
- **Playable file requirement**: **Changed for moss** (requires at least one output with
  `media_kind(leaf).is_some()`, failing with `dropped_missing` or `PlanError::Refused("No playable
  files found.")`). *Reason*: moss only imports playable media releases.
- **`Rules::owners` (Arr category media-kind map) and category-gated BDMV/VIDEO_TS rejection**:
  **Dropped**. *Reason*: `engine_usenet.rs` already passed an empty `owners` map; `moss-acquisition`'s
  `Importer` handles library/target matching itself.

### 7. Verification (`Step::Checking`, `Step::Verifying`)
- **STAT verification (`Rules::check_percent`)**: **Kept** (`SAMPLE_PERCENT = 5` default, `100` for
  full, checking distinct segments with `CONCURRENCY = 16`, trying `alternates` on 430, retrying
  transient errors up to `STAT_ATTEMPTS = 3`, failing fast on first missing media segment, dropping
  missing non-media sidecars + 1% re-sample on survivors, returning `PlanError::Unavailable` on
  transient provider outages).
- **Container signature + tail byte check (`Step::Verifying`)**: **Kept** (checks MKV/WebM,
  MP4/MOV, TS, and M2TS leading bytes and reads the final byte of each media file via
  `ReaderOpts::probe()`).
- **`Verifier` trait / `FirstCheck`**: **Dropped**. *Reason*: moss runs its own scheduled health
  checks in `moss-acquisition::usenet_health`, and `engine_usenet.rs` already passed `verifier: None`.

### 8. Inspection dry-run (`import/inspect.rs`)
- **`Inspector`, `Inspection`, `Limits`, `Access`, `ArchiveSet`, `FailureKind`, `Timings`**:
  **Dropped**. *Reason*: moss has no NZB dry-run inspection feature or API.

### 9. Progress and Release record
- **`Progress` / `Step` / `Snapshot`**: **Kept** (lock-free atomic progress with `Step` variants,
  monotonic `0..=99` percent, and `eta`).
- **`Release` record in `ImportPlan`**: **Integrated** (captures `posted_at`, `par2` volumes with
  decoded file/segment sizes from `Headers` probes, and non-PAR2 `files`, eliminating the separate
  `release_of` pass in `engine_usenet.rs`).
