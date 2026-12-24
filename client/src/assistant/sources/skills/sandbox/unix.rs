//! Running one command under bubblewrap.
//!
//! The sandbox sees the system's programs and libraries read-only, the
//! skill's folder read-only at `/skill`, and one scratch folder it may
//! write at `/work`. It has no home folder, so no mail database, keys,
//! tokens or SSH keys; the environment is cleared and `/tmp` and `/run` are
//! empty; and it has no network unless the skill is allowed one. Every
//! namespace bubblewrap can make is unshared, so the command cannot see or
//! signal the app's own processes either.
//!
//! A command allowed the network shares the computer's, and with it the
//! abstract Unix sockets the display server and some session buses listen
//! on. It runs under a seccomp filter that refuses to make a Unix socket,
//! or a Unix socket pair other than a stream or seqpacket one, so it
//! reaches the internet, the local network and any service on this
//! computer's TCP and UDP ports, localhost included, but no display,
//! session bus or other program listening on a Unix socket.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::AsyncWriteExt;

use super::{Jail, Limits, Run, collect};

/// The programs a command may start, and nothing from the person's own
/// PATH, which could point into their home folder.
const PATH: &str = "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";

/// Nix supplies a fixed tool set at build time, never the person's PATH.
const NIX_RUNTIME: Option<&str> = option_env!("PENGUIN_MAIL_SKILL_RUNTIME");

/// The top-level folders that merged-usr systems such as Ubuntu keep as
/// links into `/usr`.
const USR_LINKS: &[&str] = &["bin", "sbin", "lib", "lib32", "lib64", "libx32"];

/// Files under /etc a program needs to look up a host name and check a
/// certificate. Only a skill allowed the network gets them.
const NETWORK_ETC: &[&str] = &[
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/nsswitch.conf",
    "/etc/ssl",
    "/etc/ca-certificates",
];

/// Everything bubblewrap is told, ahead of the command itself.
pub fn arguments(jail: &Jail) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    let mut push = |parts: &[&str]| args.extend(parts.iter().map(OsString::from));
    push(&["--unshare-all"]);
    if jail.network {
        push(&["--share-net"]);
    }
    push(&["--die-with-parent", "--new-session", "--clearenv"]);
    push(&["--setenv", "HOME", "/work"]);
    push(&["--setenv", "LANG", "C.UTF-8"]);
    // The same names the Windows sandbox uses, so a skill's commands work
    // on either side.
    push(&["--setenv", "SKILL", "/skill"]);
    push(&["--setenv", "WORK", "/work"]);
    if let Some(runtime) = NIX_RUNTIME {
        // Store programs name their loaders and libraries by absolute
        // store paths. Profiles and the rest of /nix stay outside.
        push(&["--ro-bind", "/nix/store", "/nix/store"]);
        push(&["--setenv", "PATH", &format!("{runtime}/bin")]);
        push(&["--symlink", &format!("{runtime}/bin"), "/bin"]);
        push(&["--dir", "/usr/bin"]);
        push(&["--symlink", &format!("{runtime}/bin/env"), "/usr/bin/env"]);
        if jail.network {
            push(&[
                "--setenv",
                "SSL_CERT_FILE",
                &format!("{runtime}/etc/ssl/certs/ca-bundle.crt"),
            ]);
        }
    } else {
        push(&["--setenv", "PATH", PATH]);
        push(&["--ro-bind", "/usr", "/usr"]);
        for name in USR_LINKS {
            let top = Path::new("/").join(name);
            match std::fs::read_link(&top) {
                Ok(target) => {
                    let target = target.to_string_lossy().into_owned();
                    push(&["--symlink", &target, &format!("/{name}")]);
                }
                // A system that is not merged-usr keeps real folders here.
                Err(_) if top.is_dir() => {
                    let top = top.to_string_lossy().into_owned();
                    push(&["--ro-bind", &top, &top]);
                }
                Err(_) => {}
            }
        }
        // Debian points commands such as awk at their chosen program through
        // here, so without it they would not start.
        if Path::new("/etc/alternatives").is_dir() {
            push(&["--ro-bind", "/etc/alternatives", "/etc/alternatives"]);
        }
    }
    if jail.network {
        for path in NETWORK_ETC {
            push(&["--ro-bind-try", path, path]);
        }
    }
    push(&["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
    args.push("--ro-bind".into());
    args.push(jail.skill.as_os_str().to_owned());
    args.push("/skill".into());
    args.push("--bind".into());
    args.push(jail.work.as_os_str().to_owned());
    args.push("/work".into());
    // bubblewrap builds the sandbox on a fresh tmpfs, which would let a
    // command write anywhere outside the mounts above. Making it read-only
    // last leaves /work and /tmp as the only places to write.
    args.extend(["--remount-ro", "/", "--chdir", "/work"].map(OsString::from));
    args
}

/// The calls [`network_filter`] names, as this processor numbers them: its
/// audit architecture, `socket`, `socketpair` and `io_uring_setup`.
#[cfg(target_arch = "x86_64")]
const CALLS: Option<(u32, u32, u32, u32)> = Some((0xc000_003e, 41, 53, 425));
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
const CALLS: Option<(u32, u32, u32, u32)> = Some((0xc000_00b7, 198, 199, 425));
#[cfg(not(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
)))]
const CALLS: Option<(u32, u32, u32, u32)> = None;

/// The seccomp filter a command allowed the network runs under, as the
/// classic BPF bubblewrap reads: eight bytes an instruction. It refuses
/// `socket(AF_UNIX, ...)`, a `socketpair` but a stream or seqpacket one,
/// since a datagram pair's ends can be pointed at another program's socket
/// and Linux makes a raw pair a datagram one, and io_uring, which can open
/// a socket without either call. It kills a call made by another
/// architecture's numbers, such as i386 `socketcall`. `None` on a
/// processor it has no numbers for.
// shortcut: seccomp cannot see the address bind() is given, so a command can bind a stream or seqpacket pair's end to a free abstract Unix name, which the host's programs then cannot take, until it exits (it cannot listen or receive there); refuse bind() for every socket if a squatted name ever breaks a desktop service.
pub fn network_filter() -> Option<Vec<u8>> {
    let (arch, socket, socketpair, io_uring_setup) = CALLS?;
    // The codes from linux/bpf_common.h and the answers from
    // linux/seccomp.h. A jump of n skips the next n instructions.
    const LOAD: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
    const AND: u16 = 0x54; // BPF_ALU | BPF_AND | BPF_K
    const JEQ: u16 = 0x15; // BPF_JMP | BPF_JEQ | BPF_K
    const JGE: u16 = 0x35; // BPF_JMP | BPF_JGE | BPF_K
    const RET: u16 = 0x06; // BPF_RET | BPF_K
    const KILL: u32 = 0x8000_0000; // SECCOMP_RET_KILL_PROCESS
    const ERRNO: u32 = 0x0005_0000; // SECCOMP_RET_ERRNO, the errno in the low bits
    const ALLOW: u32 = 0x7fff_0000; // SECCOMP_RET_ALLOW
    const AF_UNIX: u32 = 1;
    const SOCK_STREAM: u32 = 1;
    const SOCK_SEQPACKET: u32 = 5;
    const SOCK_TYPE_MASK: u32 = 0xf;
    const EAFNOSUPPORT: u32 = 97;
    const EACCES: u32 = 13;
    let program: [(u16, u8, u8, u32); 17] = [
        // 0: the architecture the call was made for.
        (LOAD, 0, 0, 4),
        // 1: another architecture's numbers name other calls: kill (16).
        (JEQ, 0, 14, arch),
        // 2: the call's number.
        (LOAD, 0, 0, 0),
        // 3: x32 calls on x86_64 set this bit, and no aarch64 call is
        // this high: kill (16).
        (JGE, 12, 0, 0x4000_0000),
        // 4: io_uring opens sockets without socket(): refuse it (15).
        (JEQ, 10, 0, io_uring_setup),
        // 5: socket(): look at its family (11).
        (JEQ, 5, 0, socket),
        // 6: any call but socketpair(): allow (14).
        (JEQ, 0, 7, socketpair),
        // 7: socketpair()'s type, the low half of its second argument on
        // these little-endian processors,
        (LOAD, 0, 0, 24),
        // 8: without the flags that ride along with it.
        (AND, 0, 0, SOCK_TYPE_MASK),
        // 9: a stream pair: allow (14).
        (JEQ, 4, 0, SOCK_STREAM),
        // 10: a seqpacket pair: allow (14).
        (JEQ, 3, 0, SOCK_SEQPACKET),
        // 11: the family, the low half of the first argument.
        (LOAD, 0, 0, 16),
        // 12: any family but AF_UNIX: allow (14).
        (JEQ, 0, 1, AF_UNIX),
        // 13: as if the kernel had no Unix sockets.
        (RET, 0, 0, ERRNO | EAFNOSUPPORT),
        // 14
        (RET, 0, 0, ALLOW),
        // 15: a ring is refused.
        (RET, 0, 0, ERRNO | EACCES),
        // 16
        (RET, 0, 0, KILL),
    ];
    Some(
        program
            .iter()
            .flat_map(|&(code, jt, jf, k)| {
                [&code.to_ne_bytes()[..], &[jt, jf], &k.to_ne_bytes()].concat()
            })
            .collect(),
    )
}

/// Where bubblewrap finds the seccomp program in the child.
const SECCOMP_FD: i32 = 3;

/// Runs `bash -c command` in the sandbox, feeding it `stdin`.
///
/// When the time runs out, bubblewrap is killed. `--die-with-parent` takes
/// the sandbox's first process with it, and since that process is the
/// first in its own PID namespace, the kernel then kills every process the
/// command started, however it detached them.
pub async fn run(
    jail: &Jail<'_>,
    command: &str,
    stdin: Option<&str>,
    limits: Limits,
) -> std::io::Result<Run> {
    let (reader, writer) = std::io::pipe()?;
    let mut held = None;
    let mut child = {
        // The command holds its own copies of the pipe's writing end until
        // it is dropped, and the reader sees the end of the output only once
        // every copy is closed, so it lives in this block alone.
        let mut command_line = tokio::process::Command::new(jail.program);
        command_line.args(arguments(jail));
        if jail.network {
            // The filter goes in a pipe small enough to hold it whole, and
            // the child gets the reading end as its file 3.
            let program = network_filter().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    mailrs_domain::translate::gettext(
                        "The sandbox cannot let scripts reach the internet on this kind of processor.",
                    ),
                )
            })?;
            let (filter, mut writer) = std::io::pipe()?;
            std::io::Write::write_all(&mut writer, &program)?;
            drop(writer);
            command_line.args(["--seccomp", &SECCOMP_FD.to_string()]);
            use std::os::fd::AsRawFd;
            let from = filter.as_raw_fd();
            unsafe extern "C" {
                fn dup2(from: i32, to: i32) -> i32;
            }
            // SAFETY: `dup2` is async-signal-safe, which is all `pre_exec`
            // may call; it also clears the close-on-exec flag on the copy.
            unsafe {
                command_line.pre_exec(move || match dup2(from, SECCOMP_FD) {
                    -1 => Err(std::io::Error::last_os_error()),
                    _ => Ok(()),
                });
            }
            // Kept open until the child has started.
            held = Some(filter);
        }
        command_line
            .arg("--")
            .args(["/bin/bash", "-c", command])
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(writer.try_clone()?)
            .stderr(writer)
            .kill_on_drop(true);
        command_line.spawn()?
    };
    drop(held);
    let cap = limits.output;
    let collected = tokio::task::spawn_blocking(move || collect(reader, cap));
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let text = text.to_string();
        // A command that never reads its input must not hold up the rest.
        tokio::spawn(async move {
            let _ = pipe.write_all(text.as_bytes()).await;
        });
    }
    let (status, timed_out) = match tokio::time::timeout(limits.time, child.wait()).await {
        Ok(status) => (Some(status?), false),
        Err(_) => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            (None, true)
        }
    };
    let (bytes, truncated) = collected.await.map_err(std::io::Error::other)?;
    Ok(Run {
        output: String::from_utf8_lossy(&bytes).into_owned(),
        truncated,
        exit_code: status.and_then(|status| status.code()),
        timed_out,
    })
}

/// Where bubblewrap is, if it is installed.
pub fn find_bwrap() -> Option<PathBuf> {
    let on_path = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .map(|dir| dir.join("bwrap"));
    std::iter::once(PathBuf::from("/usr/bin/bwrap"))
        .chain(on_path)
        .find(|path| path.is_file())
}

pub(super) fn probe() -> Result<PathBuf, String> {
    let Some(bwrap) = find_bwrap() else {
        return Err(mailrs_domain::translate::gettext(
            "Skill scripts need bubblewrap, which is not installed. Install the bubblewrap package to run them.",
        ));
    };
    let empty = std::env::temp_dir();
    let jail = Jail {
        program: &bwrap,
        skill: &empty,
        work: &empty,
        network: false,
    };
    let output = std::process::Command::new(&bwrap)
        .args(arguments(&jail))
        .args(["--", "/bin/true"])
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(output) if output.status.success() => Ok(bwrap),
        Ok(output) => Err(mailrs_domain::translate::fill(
            &mailrs_domain::translate::gettext(
                "Skill scripts cannot run: bubblewrap failed to start a sandbox ({reason}).",
            ),
            &[("reason", String::from_utf8_lossy(&output.stderr).trim())],
        )),
        Err(err) => Err(mailrs_domain::translate::fill(
            &mailrs_domain::translate::gettext(
                "Skill scripts cannot run: bubblewrap failed to start a sandbox ({reason}).",
            ),
            &[("reason", &err.to_string())],
        )),
    }
}
