# kownip patches to nfsserve

This is huggingface/nfsserve 0.11.0 (BSD-3-Clause, `LICENSE` kept), from commit
`327b45530f04664da678297ce2568c47bf3fbf81` (2026-10-14). moss uses it to serve the
library as a read-only NFSv3 export (`src/export/nfs/`). Every change is marked
`KOWNIP-PATCH` in the source. The diff against upstream `src/` is 6 files, +349/-33.

No upstream PR is open. The last section is the description to use if one is.

## Patches

### 1. `src/transaction_tracker.rs`: O(1) retransmission expiry

**Why.** Each RPC call ran `HashMap::retain` over every call from the last
`retention_period` (60 s), while holding the tracker's one mutex. So each call cost
O(calls in the last minute). A sequential read at 1 GB/s with 1 MiB READs is about
60 000 calls a minute. The read got slower as it went on, and all connections waited
on that mutex.

**What.** The map stays for lookups. Beside it is a `VecDeque` of completed calls,
oldest first, with the instant each one completed. Expiry pops from the front while the
front is older than the retention. Each completed call is pushed once and popped once,
so the cost is O(1) amortised. The semantics do not change: a call in progress is never
forgotten, a completed call is forgotten `retention_period` after it completed, and a
second `mark_processed` does nothing. A test clock (`with_clock`) was added.

**Tests** (in the file):
- a retransmit inside the window is detected
- an expired entry is gone
- a call in progress never expires
- a second mark does not queue the call again
- the cost stays flat over 100 000 calls

### 2. `src/rpcwire.rs`: mark a call processed however it ends

**Why.** `mark_processed` ran only after the handler returned. If a connection closed
while a call was running, the future was dropped and the call stayed `InProgress`
forever. A call in progress never expires, so the tracker grew for as long as the
server ran.

**What.** A `MarkOnDrop` guard marks the call when it drops: on success, on error, or
when the future is cancelled.

### 3. `src/tcp.rs`: `NFSTcpListener::handle_until(stop)`

**Why.** `handle_forever` cannot be stopped. moss turns the export on and off, and
moves its port, while it runs. Also, `handle_forever` panics when a peer address cannot
be read (the peer closed before accept), and any accept error ends the loop.

**What.** `handle_until(watch::Receiver<bool>)` serves connections until `stop` holds
`true` or its sender is dropped. Each connection task also watches `stop`, so stopping
closes every connection at once and a client sees the server go away. A connection
with no peer address is skipped. Aborted, reset and interrupted accepts do not end the
loop. `handle_forever` does not change.

### 4. `src/vfs.rs` and `src/nfs_handlers.rs`: READDIR pages

**Why.** The default `readdir_simple(dirid, count)` always started at cookie 0. A plain
READDIR (not READDIRPLUS) of a folder bigger than one reply returned the first page
for every cookie, so a client looped or saw duplicates.

**What.** `readdir_simple` takes `start_after` and passes it to `readdir`.
`nfsproc3_readdir` passes `args.cookie`. This is a change to the trait's signature,
which matters for an upstream PR.

### 5. `src/nfs_handlers.rs`: MKNOD, LINK and COMMIT give ROFS

**Why.** These went to the default arm and got `PROC_UNAVAIL`. A client reports that
as an RPC failure, not as a read-only file system.

**What.** `nfsproc3_unsupported_change` answers each one with its failure body:
`NFS3ERR_ROFS` when the VFS is read-only, `NFS3ERR_NOTSUPP` when it is read-write.
There are no attributes. LINK gets a `post_op_attr` followed by a `wcc_data`; MKNOD and
COMMIT get a `wcc_data`.

### 6. `src/nfs_handlers.rs`: saturating `maxcount` and `dircount`

**Why.** `args.maxcount as usize - 128` (READDIRPLUS) and `args.dircount as usize -
128` (READDIR) underflow when a client sends a value below 128. That panics in a debug
build, and in a release build it gives a huge limit.

**What.** `saturating_sub(128)`.

### 7. `src/fs_util.rs`: std `File::set_times`

**Why.** filetime's `set_file_atime` and `set_file_mtime` give deprecation warnings,
and moss builds with `-D warnings`.

**What.** `path_setattr` builds a `std::fs::FileTimes` and calls `File::set_times`
once, only when a time was asked for. Errors are ignored, as before. Only the
read-write mirror file system uses this; moss does not. filetime stays a dependency
(`nfs.rs` converts `nfstime3` to `FileTime`).

### 8. `Cargo.toml`

- `publish = false`.
- The `demo` feature, its optional dependencies (`tracing-subscriber`, `intaglio`)
  and the `[[example]]` entries are removed. The examples are not in the published
  crate, so they would not build.

## Upstream patch description (not sent)

> **Fix retransmission tracker cost and leak; stoppable listener; READDIR paging**
>
> - `TransactionTracker`: expiry walked every remembered call on every RPC under one
>   mutex (O(n) per call, about 60k entries at 1 GB/s). Replace it with a
>   completion-ordered queue: O(1) amortised, same semantics. Includes tests and a
>   100k-call cost test.
> - `handle_rpc`: mark the call processed with a drop guard, so a call cut off by a
>   closed connection does not stay `InProgress` (and so remembered) forever.
> - `NFSTcpListener::handle_until(watch::Receiver<bool>)`: a listener that can be
>   stopped, and that closes its connections when it stops. It skips peers that are
>   gone instead of panicking, and continues after per-connection accept errors.
> - `NFSFileSystem::readdir_simple` takes `start_after` (breaking trait change).
>   READDIR passes the cookie, so folders bigger than one reply page correctly
>   instead of repeating the first page.
> - MKNOD, LINK and COMMIT answer `NFS3ERR_ROFS` on a read-only VFS (else
>   `NFS3ERR_NOTSUPP`), not `PROC_UNAVAIL`.
> - Saturating `maxcount`/`dircount - 128`, so small client values cannot underflow.
> - `path_setattr` uses `std::fs::File::set_times` instead of deprecated filetime
>   calls.
