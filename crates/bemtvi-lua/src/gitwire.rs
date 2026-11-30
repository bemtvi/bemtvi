//! The `btv.git` off-tick op wire codec — [`GitJob`] / [`GitValue`] / [`GitError`] ⟷
//! [`rmpv::Value`]. The git twin of [`fswire`](crate::fswire), used by the `git_op`
//! leg (a native-daemon or web session routing `btv.git.*` ops to the daemon, where the
//! files — and the gix engine — live):
//!
//! - the **daemon** decodes the request map into a [`GitJob`] ([`git_job_from_value`]),
//!   runs it through `bemtvi_git::run_git_job`, and encodes the typed result back
//!   ([`git_result_to_value`]);
//! - the **edit-host** (native-daemon actor / wasm) decodes that reply into the
//!   `Result<GitValue, GitError>` it marshals into the resolved / rejected Lua value
//!   ([`git_result_from_value`]).
//!
//! Native-**bare** never touches this — it runs [`GitJob`]s on the event-loop actor
//! against the local gix engine directly. The codec works on [`rmpv::Value`] only (no
//! `mlua` / transport / gix types) so it is shared across both ends in lock-step, and
//! `show`'s blob rides as msgpack `bin` (`Value::Binary`) so raw content crosses intact.
//!
//! ### Wire shapes
//!
//! **Request (read)** — `{ op = "discover", path }`, `{ op = "head", path }`, `{ op =
//! "show", file, rev, merge_base? }`, `{ op = "diff_file", path, file, rev?, merge_base, text? }`,
//! `{ op = "status", path, ignored, untracked_all, rev?, merge_base }`, `{ op = "blame",
//! file, rev? }`, `{ op = "commit", path, rev }`.
//! **Request (mutation)** — `{ op = "clone", url, dir, depth?, branch? }`, `{ op =
//! "checkout", dir, rev, detach }`, `{ op = "fetch", dir, unshallow }`, `{ op = "pull",
//! dir }`, `{ op = "submodule_update",
//! dir, init, recursive }`.
//!
//! **Reply** — `["ok", <git-value>]` on success, `["err", code, message]` on a reject.
//! The `<git-value>` is a tagged array: `["nil"]` / `["cloned", dir]` / `["pull",
//! updated, sha]` / `["bytes", <bin>]` / `["discover", root, git_dir, prefix]` /
//! `["head", branch|nil, detached, sha]` / `["diff", added, changed, removed,
//! [[o_start,o_count,n_start,n_count], …], ignored, notice|nil, binary, untracked]` / `["status",
//! dirty, [[path, index, worktree, orig_path], …], notice|nil]` / `["blame", <bin>,
//! [[start, count, orig_start, sha, file, previous_file|nil], …], [<commit>, …]]` /
//! `["commit", <commit>]`, a
//! `<commit>` being `[sha, [parent, …], author, email, time, summary, message]`.

use crate::ops::{
    GitBlameEntry, GitCommitInfo, GitError, GitHunk, GitJob, GitStatusEntry, GitValue,
};
use rmpv::Value;

/// Decode a [`GitJob`] request map (the daemon side). The op name rides in the error so a
/// malformed / unknown request fails loud rather than silently mapping to a default op.
pub fn git_job_from_value(v: &Value) -> Result<GitJob, String> {
    let get = |key: &str| map_get(v, key);
    let op = get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| "git_op: request has no 'op' field".to_string())?;
    let str_field = |key: &str| -> Result<String, String> {
        get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| format!("git_op: op '{op}' missing string field '{key}'"))
    };
    // Optional booleans: a missing key is the field's default (an older peer that
    // predates the flag means the pre-flag behavior), a *present* non-bool is a
    // first-party wire bug and fails loud instead of decoding to the default and
    // hiding it — the module's stated policy (see the doc header).
    let bool_field = |key: &str, op_name: &str| -> Result<bool, String> {
        match get(key) {
            None => Ok(false),
            Some(v) => v
                .as_bool()
                .ok_or_else(|| format!("git_op: op '{op_name}' has a non-boolean '{key}'")),
        }
    };
    // Optional strings: a missing key is None, a present non-string fails loud.
    let opt_str_field = |key: &str| -> Result<Option<String>, String> {
        match get(key) {
            None => Ok(None),
            Some(v) => v
                .as_str()
                .map(|s| Some(s.to_string()))
                .ok_or_else(|| format!("git_op: op '{op}' has a non-string '{key}'")),
        }
    };
    Ok(match op {
        "discover" => GitJob::Discover {
            path: str_field("path")?,
        },
        "head" => GitJob::Head {
            path: str_field("path")?,
        },
        "show" => GitJob::Show {
            file: str_field("file")?,
            rev: str_field("rev")?,
            merge_base: bool_field("merge_base", "show")?,
        },
        "diff_file" => GitJob::DiffFile {
            path: str_field("path")?,
            file: str_field("file")?,
            rev: opt_str_field("rev")?,
            merge_base: bool_field("merge_base", "diff_file")?,
            // Present but not a byte string fails loud: decoding it to empty bytes would
            // diff the file as if the buffer had been cleared.
            text: get("text")
                .map(|t| {
                    value_to_bytes(t)
                        .map_err(|e| format!("git_op: op 'diff_file' has a bad 'text': {e}"))
                })
                .transpose()?,
        },
        "status" => GitJob::Status {
            path: str_field("path")?,
            ignored: bool_field("ignored", "status")?,
            untracked_all: bool_field("untracked_all", "status")?,
            rev: opt_str_field("rev")?,
            merge_base: bool_field("merge_base", "status")?,
            mtime: bool_field("mtime", "status")?,
        },
        "clone" => {
            GitJob::Clone {
                url: str_field("url")?,
                dir: str_field("dir")?,
                // `depth`/`branch` are optional; a missing key is None (full history /
                // remote-default branch), not an error. An out-of-range `depth` fails loud
                // like the native-bare decode (mlua's `u32` conversion rejects it) rather
                // than silently truncating to a wrong shallow depth.
                depth: get("depth")
                    .map(|d| {
                        u32::try_from(d.as_u64().ok_or_else(|| {
                            "git_op: op 'clone' has a non-integer 'depth'".to_string()
                        })?)
                        .map_err(|_| "git_op: op 'clone' depth exceeds the u32 range".to_string())
                    })
                    .transpose()?,
                // Optional; a missing key is None (the remote's default branch), a
                // present non-string is a first-party wire bug and fails loud.
                branch: match get("branch") {
                    None => None,
                    Some(v) => Some(v.as_str().map(str::to_string).ok_or_else(|| {
                        "git_op: op 'clone' has a non-string 'branch'".to_string()
                    })?),
                },
            }
        }
        "blame" => GitJob::Blame {
            file: str_field("file")?,
            rev: opt_str_field("rev")?,
        },
        "commit" => GitJob::Commit {
            path: str_field("path")?,
            rev: str_field("rev")?,
        },
        "checkout" => GitJob::Checkout {
            dir: str_field("dir")?,
            rev: str_field("rev")?,
            detach: bool_field("detach", "checkout")?,
        },
        "fetch" => GitJob::Fetch {
            dir: str_field("dir")?,
            unshallow: bool_field("unshallow", "fetch")?,
        },
        "pull" => GitJob::Pull {
            dir: str_field("dir")?,
        },
        "submodule_update" => GitJob::SubmoduleUpdate {
            dir: str_field("dir")?,
            init: bool_field("init", "submodule_update")?,
            recursive: bool_field("recursive", "submodule_update")?,
        },
        other => return Err(format!("git_op: unknown op '{other}'")),
    })
}

/// Encode a [`GitJob`] into its request map — the inverse of [`git_job_from_value`], the
/// edit-host side. The actor sends a whole job over the `git_op` leg in one round-trip;
/// the daemon runs `bemtvi_git::run_git_job` there.
pub fn git_job_to_value(job: &GitJob) -> Value {
    fn m(pairs: Vec<(&str, Value)>) -> Value {
        Value::Map(
            pairs
                .into_iter()
                .map(|(k, v)| (Value::from(k), v))
                .collect(),
        )
    }
    match job {
        GitJob::Discover { path } => m(vec![
            ("op", "discover".into()),
            ("path", path.as_str().into()),
        ]),
        GitJob::Head { path } => m(vec![("op", "head".into()), ("path", path.as_str().into())]),
        GitJob::Show {
            file,
            rev,
            merge_base,
        } => {
            let mut pairs = vec![
                ("op", "show".into()),
                ("file", file.as_str().into()),
                ("rev", rev.as_str().into()),
            ];
            // Only when set: an older daemon then still decodes the request.
            if *merge_base {
                pairs.push(("merge_base", true.into()));
            }
            m(pairs)
        }
        GitJob::DiffFile {
            path,
            file,
            rev,
            merge_base,
            text,
        } => {
            let mut pairs = vec![
                ("op", "diff_file".into()),
                ("path", path.as_str().into()),
                ("file", file.as_str().into()),
                ("merge_base", (*merge_base).into()),
            ];
            // Optional keys only when set, so the peer decodes them back to None.
            if let Some(r) = rev {
                pairs.push(("rev", r.as_str().into()));
            }
            if let Some(t) = text {
                pairs.push(("text", Value::Binary(t.clone())));
            }
            m(pairs)
        }
        GitJob::Status {
            path,
            ignored,
            untracked_all,
            rev,
            merge_base,
            mtime,
        } => {
            let mut pairs = vec![
                ("op", "status".into()),
                ("path", path.as_str().into()),
                ("ignored", (*ignored).into()),
                ("untracked_all", (*untracked_all).into()),
                ("merge_base", (*merge_base).into()),
            ];
            // Only when asked, so an older daemon sees the request it always did.
            if *mtime {
                pairs.push(("mtime", true.into()));
            }
            if let Some(r) = rev {
                pairs.push(("rev", r.as_str().into()));
            }
            m(pairs)
        }
        GitJob::Clone {
            url,
            dir,
            depth,
            branch,
        } => {
            let mut pairs = vec![
                ("op", "clone".into()),
                ("url", url.as_str().into()),
                ("dir", dir.as_str().into()),
            ];
            // Only send the optional keys when set, so the daemon side decodes them
            // back to None rather than a spurious 0 / empty string.
            if let Some(d) = depth {
                pairs.push(("depth", Value::from(*d)));
            }
            if let Some(b) = branch {
                pairs.push(("branch", b.as_str().into()));
            }
            m(pairs)
        }
        GitJob::Checkout { dir, rev, detach } => m(vec![
            ("op", "checkout".into()),
            ("dir", dir.as_str().into()),
            ("rev", rev.as_str().into()),
            ("detach", Value::from(*detach)),
        ]),
        GitJob::Fetch { dir, unshallow } => m(vec![
            ("op", "fetch".into()),
            ("dir", dir.as_str().into()),
            ("unshallow", Value::from(*unshallow)),
        ]),
        GitJob::Blame { file, rev } => {
            let mut pairs = vec![("op", "blame".into()), ("file", file.as_str().into())];
            if let Some(r) = rev {
                pairs.push(("rev", r.as_str().into()));
            }
            m(pairs)
        }
        GitJob::Commit { path, rev } => m(vec![
            ("op", "commit".into()),
            ("path", path.as_str().into()),
            ("rev", rev.as_str().into()),
        ]),
        GitJob::Pull { dir } => m(vec![("op", "pull".into()), ("dir", dir.as_str().into())]),
        GitJob::SubmoduleUpdate {
            dir,
            init,
            recursive,
        } => m(vec![
            ("op", "submodule_update".into()),
            ("dir", dir.as_str().into()),
            ("init", Value::from(*init)),
            ("recursive", Value::from(*recursive)),
        ]),
    }
}

/// Encode an op's outcome into the `["ok", <git-value>] | ["err", code, message]` reply
/// envelope (the daemon side).
pub fn git_result_to_value(result: &Result<GitValue, GitError>) -> Value {
    match result {
        Ok(value) => Value::Array(vec![Value::from("ok"), git_value_to_value(value)]),
        Err(e) => Value::Array(vec![
            Value::from("err"),
            Value::from(e.code.as_str()),
            Value::from(e.message.as_str()),
        ]),
    }
}

/// Decode the `["ok", …] | ["err", …]` reply envelope back into the typed outcome (the
/// edit-host side). A reply that doesn't match either shape is itself a loud [`GitError`].
pub fn git_result_from_value(v: &Value) -> Result<GitValue, GitError> {
    let arr = v
        .as_array()
        .ok_or_else(|| wire_error("reply is not an array"))?;
    match arr.first().and_then(Value::as_str) {
        Some("ok") => {
            let payload = arr
                .get(1)
                .ok_or_else(|| wire_error("ok reply has no value"))?;
            git_value_from_value(payload)
        }
        Some("err") => Err(GitError {
            code: arr
                .get(1)
                .and_then(Value::as_str)
                .unwrap_or("EGIT")
                .to_string(),
            message: arr
                .get(2)
                .and_then(Value::as_str)
                .unwrap_or("git_op error")
                .to_string(),
        }),
        _ => Err(wire_error("reply tag is neither 'ok' nor 'err'")),
    }
}

/// Encode a [`GitValue`] into its tagged-array wire form.
fn git_value_to_value(value: &GitValue) -> Value {
    match value {
        GitValue::Nil => Value::Array(vec![Value::from("nil")]),
        GitValue::Cloned(dir) => {
            Value::Array(vec![Value::from("cloned"), Value::from(dir.as_str())])
        }
        GitValue::Pull { updated, sha } => Value::Array(vec![
            Value::from("pull"),
            Value::from(*updated),
            Value::from(sha.as_str()),
        ]),
        GitValue::Bytes(bytes) => {
            Value::Array(vec![Value::from("bytes"), Value::Binary(bytes.clone())])
        }
        GitValue::Discover {
            root,
            git_dir,
            prefix,
        } => Value::Array(vec![
            Value::from("discover"),
            Value::from(root.as_str()),
            Value::from(git_dir.as_str()),
            Value::from(prefix.as_str()),
        ]),
        GitValue::Head {
            branch,
            detached,
            sha,
        } => Value::Array(vec![
            Value::from("head"),
            branch.as_deref().map_or(Value::Nil, Value::from),
            Value::from(*detached),
            Value::from(sha.as_str()),
        ]),
        GitValue::Diff {
            added,
            changed,
            removed,
            hunks,
            ignored,
            untracked,
            notice,
            binary,
        } => {
            let rows = hunks
                .iter()
                .map(|h| {
                    Value::Array(vec![
                        Value::from(h.old_start),
                        Value::from(h.old_count),
                        Value::from(h.new_start),
                        Value::from(h.new_count),
                    ])
                })
                .collect();
            Value::Array(vec![
                Value::from("diff"),
                Value::from(*added),
                Value::from(*changed),
                Value::from(*removed),
                Value::Array(rows),
                Value::from(*ignored),
                notice.as_deref().map_or(Value::Nil, Value::from),
                Value::from(*binary),
                Value::from(*untracked),
            ])
        }
        GitValue::Status {
            dirty,
            entries,
            notice,
        } => {
            let rows = entries
                .iter()
                .map(|e| {
                    let mut row = vec![
                        Value::from(e.path.as_str()),
                        Value::from(e.index.as_str()),
                        Value::from(e.worktree.as_str()),
                        Value::from(e.orig_path.as_str()),
                    ];
                    // Trailing, and only when known: an older peer reads four fields.
                    if e.mtime.is_some() || e.kind.is_some() {
                        row.push(e.mtime.map_or(Value::Nil, Value::F64));
                        row.push(e.kind.as_deref().map_or(Value::Nil, Value::from));
                    }
                    Value::Array(row)
                })
                .collect();
            Value::Array(vec![
                Value::from("status"),
                Value::from(*dirty),
                Value::Array(rows),
                notice.as_deref().map_or(Value::Nil, Value::from),
            ])
        }
        GitValue::Blame {
            text,
            entries,
            commits,
        } => {
            let rows = entries
                .iter()
                .map(|e| {
                    Value::Array(vec![
                        Value::from(e.start),
                        Value::from(e.count),
                        Value::from(e.orig_start),
                        Value::from(e.sha.as_str()),
                        Value::from(e.file.as_str()),
                        e.previous_file.as_deref().map_or(Value::Nil, Value::from),
                    ])
                })
                .collect();
            Value::Array(vec![
                Value::from("blame"),
                Value::Binary(text.clone()),
                Value::Array(rows),
                Value::Array(commits.iter().map(commit_to_value).collect()),
            ])
        }
        GitValue::Commit(c) => Value::Array(vec![Value::from("commit"), commit_to_value(c)]),
    }
}

/// A [`GitCommitInfo`] as `[sha, [parent, …], author, email, time, summary, message]`.
fn commit_to_value(c: &GitCommitInfo) -> Value {
    Value::Array(vec![
        Value::from(c.sha.as_str()),
        Value::Array(c.parents.iter().map(|p| Value::from(p.as_str())).collect()),
        Value::from(c.author.as_str()),
        Value::from(c.email.as_str()),
        Value::from(c.time),
        Value::from(c.summary.as_str()),
        Value::from(c.message.as_str()),
    ])
}

/// Decode a `<commit>` array. A malformed one is a loud wire error: blame and commit
/// have nothing to show without it.
fn commit_from_value(v: &Value) -> Result<GitCommitInfo, GitError> {
    let a = v
        .as_array()
        .ok_or_else(|| wire_error("commit is not an array"))?;
    let str_at = |i: usize| -> Result<String, GitError> {
        a.get(i)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| wire_error(&format!("commit field {i} is not a string")))
    };
    let parents = a
        .get(1)
        .and_then(Value::as_array)
        .ok_or_else(|| wire_error("commit parents are not an array"))?
        .iter()
        .map(|p| {
            p.as_str()
                .map(str::to_string)
                .ok_or_else(|| wire_error("commit parent is not a string"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(GitCommitInfo {
        sha: str_at(0)?,
        parents,
        author: str_at(2)?,
        email: str_at(3)?,
        time: a
            .get(4)
            .and_then(Value::as_i64)
            .ok_or_else(|| wire_error("commit time is not an integer"))?,
        summary: str_at(5)?,
        message: str_at(6)?,
    })
}

/// Decode the `[[start, count, orig_start, sha, file, previous_file|nil], …]` blame runs. Unlike a status
/// row, a malformed run fails loud: dropping one would leave lines unattributed.
fn decode_blame_entries(v: Option<&Value>) -> Result<Vec<GitBlameEntry>, GitError> {
    let rows = v
        .and_then(Value::as_array)
        .ok_or_else(|| wire_error("blame runs are not an array"))?;
    rows.iter()
        .map(|row| {
            let a = row
                .as_array()
                .ok_or_else(|| wire_error("blame run is not an array"))?;
            let u32_at = |i: usize| -> Result<u32, GitError> {
                a.get(i)
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| wire_error(&format!("blame run field {i} is not a u32")))
            };
            let str_at = |i: usize| -> Result<String, GitError> {
                a.get(i)
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .ok_or_else(|| wire_error(&format!("blame run field {i} is not a string")))
            };
            Ok(GitBlameEntry {
                start: u32_at(0)?,
                count: u32_at(1)?,
                orig_start: u32_at(2)?,
                sha: str_at(3)?,
                file: str_at(4)?,
                // nil (or absent, from an older peer): no previous path known.
                previous_file: match a.get(5) {
                    None | Some(Value::Nil) => None,
                    Some(v) => Some(
                        v.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| wire_error("blame run field 5 is not a string"))?,
                    ),
                },
            })
        })
        .collect()
}

/// Decode a tagged-array [`GitValue`]. An unknown / malformed tag is a loud [`GitError`].
fn git_value_from_value(v: &Value) -> Result<GitValue, GitError> {
    let arr = v
        .as_array()
        .ok_or_else(|| wire_error("git value is not an array"))?;
    let tag = arr
        .first()
        .and_then(Value::as_str)
        .ok_or_else(|| wire_error("git value has no tag"))?;
    let str_at = |i: usize| arr.get(i).and_then(Value::as_str).unwrap_or("").to_string();
    let u32_at = |i: usize| arr.get(i).and_then(Value::as_u64).unwrap_or(0) as u32;
    Ok(match tag {
        "nil" => GitValue::Nil,
        "cloned" => GitValue::Cloned(str_at(1)),
        "pull" => GitValue::Pull {
            updated: arr.get(1).and_then(Value::as_bool).unwrap_or(false),
            sha: str_at(2),
        },
        "bytes" => GitValue::Bytes(
            arr.get(1)
                .map(value_to_bytes)
                .transpose()
                .map_err(|e| wire_error(&format!("bytes reply: {e}")))?
                .unwrap_or_default(),
        ),
        "discover" => GitValue::Discover {
            root: str_at(1),
            git_dir: str_at(2),
            prefix: str_at(3),
        },
        "head" => GitValue::Head {
            // A msgpack nil branch decodes back to `None` (a detached HEAD).
            branch: arr.get(1).and_then(Value::as_str).map(str::to_string),
            detached: arr.get(2).and_then(Value::as_bool).unwrap_or(false),
            sha: str_at(3),
        },
        "diff" => GitValue::Diff {
            added: u32_at(1),
            changed: u32_at(2),
            removed: u32_at(3),
            hunks: decode_hunks(arr.get(4)),
            // Absent from an older peer: not known to be ignored.
            ignored: arr.get(5).and_then(Value::as_bool).unwrap_or(false),
            notice: arr.get(6).and_then(Value::as_str).map(str::to_string),
            // Absent from an older peer: line hunks were computed.
            binary: arr.get(7).and_then(Value::as_bool).unwrap_or(false),
            // Absent from an older peer: not known to be untracked.
            untracked: arr.get(8).and_then(Value::as_bool).unwrap_or(false),
        },
        "status" => GitValue::Status {
            dirty: arr.get(1).and_then(Value::as_bool).unwrap_or(false),
            entries: decode_status_entries(arr.get(2)),
            notice: arr.get(3).and_then(Value::as_str).map(str::to_string),
        },
        "blame" => GitValue::Blame {
            text: arr
                .get(1)
                .map(value_to_bytes)
                .transpose()
                .map_err(|e| wire_error(&format!("blame reply: {e}")))?
                .ok_or_else(|| wire_error("blame reply has no text"))?,
            entries: decode_blame_entries(arr.get(2))?,
            commits: arr
                .get(3)
                .and_then(Value::as_array)
                .ok_or_else(|| wire_error("blame commits are not an array"))?
                .iter()
                .map(commit_from_value)
                .collect::<Result<Vec<_>, _>>()?,
        },
        "commit" => GitValue::Commit(commit_from_value(
            arr.get(1)
                .ok_or_else(|| wire_error("commit reply has no commit"))?,
        )?),
        other => return Err(wire_error(&format!("unknown git value tag '{other}'"))),
    })
}

/// Decode the `[[o_start, o_count, n_start, n_count], …]` hunk list (skipping a malformed
/// row rather than failing the whole diff).
fn decode_hunks(v: Option<&Value>) -> Vec<GitHunk> {
    v.and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let a = row.as_array()?;
                    let u32_at = |i: usize| a.get(i).and_then(Value::as_u64).unwrap_or(0) as u32;
                    Some(GitHunk {
                        old_start: u32_at(0),
                        old_count: u32_at(1),
                        new_start: u32_at(2),
                        new_count: u32_at(3),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Decode the `[[path, index, worktree, orig_path, mtime?, type?], …]` status list
/// (skipping a malformed row). `orig_path` is absent for a non-rename and defaults to
/// empty; `mtime` (a float, or an integer from a re-encoding peer) and `type` only
/// ride when asked for.
fn decode_status_entries(v: Option<&Value>) -> Vec<GitStatusEntry> {
    v.and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let a = row.as_array()?;
                    Some(GitStatusEntry {
                        path: a.first()?.as_str()?.to_string(),
                        index: a.get(1).and_then(Value::as_str).unwrap_or(" ").to_string(),
                        worktree: a.get(2).and_then(Value::as_str).unwrap_or(" ").to_string(),
                        orig_path: a.get(3).and_then(Value::as_str).unwrap_or("").to_string(),
                        mtime: a.get(4).and_then(Value::as_f64),
                        kind: a.get(5).and_then(Value::as_str).map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Look up `key` in a `Value::Map` keyed by string (the request map).
fn map_get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_map()?
        .iter()
        .find(|(k, _)| k.as_str() == Some(key))
        .map(|(_, val)| val)
}

/// Bytes out of a wire value: a msgpack `bin` (the faithful form), or — defensively — a
/// string / integer array.
fn value_to_bytes(v: &Value) -> Result<Vec<u8>, String> {
    match v {
        Value::Binary(b) => Ok(b.clone()),
        Value::String(s) => Ok(s.as_bytes().to_vec()),
        Value::Array(items) => items
            .iter()
            .map(|n| {
                let b = n
                    .as_u64()
                    .ok_or_else(|| "byte-array element is not an integer".to_string())?;
                u8::try_from(b).map_err(|_| "byte-array element exceeds the u8 range".to_string())
            })
            .collect(),
        other => Err(format!("expected a byte string, got {other:?}")),
    }
}

/// A malformed-wire [`GitError`] (the reply didn't match the protocol). `EWIRE` marks a
/// transport/codec fault, distinct from a real git error code.
fn wire_error(detail: &str) -> GitError {
    GitError {
        code: "EWIRE".to_string(),
        message: format!("git_op: {detail}"),
    }
}
