//! systemd-logind session integration.
//!
//! Instead of running with `CAP_SYS_ADMIN` and opening `/dev/dri/card0`
//! directly, the compositor asks logind for the device. Logind hands back an
//! already-authorised fd (DRM master included when session control is held)
//! and takes it away again on VT switches, telling us through
//! `PauseDevice`/`ResumeDevice` signals.

use std::os::unix::fs::MetadataExt;
use std::os::unix::io::OwnedFd as RawOwnedFd;
use std::path::Path;
use std::sync::mpsc::Sender;
use std::thread;

use anyhow::{Context, Result};
use zbus::blocking::{Connection, MessageIterator};
use zbus::match_rule::MatchRule;
use zbus::message::Type;
use zbus::zvariant::{OwnedFd, OwnedObjectPath};

const LOGIND: &str = "org.freedesktop.login1";
const MANAGER_PATH: &str = "/org/freedesktop/login1";
const MANAGER_IFACE: &str = "org.freedesktop.login1.Manager";
const SESSION_IFACE: &str = "org.freedesktop.login1.Session";

/// Events delivered from the logind signal thread.
pub enum SessionEvent {
    /// The DRM device was revoked; the fd must be closed and rendering paused.
    Pause,
    /// The DRM device is available again with a fresh fd.
    Resume(RawOwnedFd),
    /// The signal stream ended (bus gone or session removed).
    Disconnect,
}

pub struct Logind {
    conn: Connection,
    session_path: OwnedObjectPath,
    seat_path: OwnedObjectPath,
    session_id: String,
    card_major: u64,
    card_minor: u64,
}

impl Logind {
    /// Attach to the logind session owning this process and take control of it.
    ///
    /// Fails when the process is not part of a logind session (for example a
    /// plain SSH shell), in which case the caller falls back to direct KMS.
    pub fn connect(card_path: &str) -> Result<Self> {
        let conn = Connection::system().context("connect system bus")?;

        let reply = conn
            .call_method(
                Some(LOGIND),
                MANAGER_PATH,
                Some(MANAGER_IFACE),
                "GetSessionByPID",
                &(std::process::id(),),
            )
            .context("GetSessionByPID (not running inside a logind session?)")?;
        let session_path: OwnedObjectPath = reply.body().deserialize()?;

        let session_id = decode_session_id(session_path.as_str());

        // Remote/SSH sessions are "online" but not on a VT; taking control of
        // them would leave the DRM device permanently paused.
        let reply = conn
            .call_method(
                Some(LOGIND),
                session_path.as_str(),
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(SESSION_IFACE, "Active"),
            )
            .context("Session.Active property")?;
        let body = reply.body();
        let active: zbus::zvariant::Value = body.deserialize()?;
        let active = active.downcast::<bool>().unwrap_or(false);
        if !active {
            anyhow::bail!("session {session_id} is not active on a VT");
        }

        let reply = conn
            .call_method(
                Some(LOGIND),
                session_path.as_str(),
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(SESSION_IFACE, "Seat"),
            )
            .context("Session.Seat property")?;
        let body = reply.body();
        let seat_value: zbus::zvariant::Value = body.deserialize()?;
        let seat = seat_value.downcast::<String>().unwrap_or_default();
        let reply = conn
            .call_method(
                Some(LOGIND),
                MANAGER_PATH,
                Some(MANAGER_IFACE),
                "GetSeat",
                &(seat.as_str(),),
            )
            .context("Manager.GetSeat")?;
        let body = reply.body();
        let seat_path: OwnedObjectPath = body.deserialize()?;

        conn.call_method(
            Some(LOGIND),
            session_path.as_str(),
            Some(SESSION_IFACE),
            "TakeControl",
            &(false,),
        )
        .context("Session.TakeControl")?;

        let meta =
            std::fs::metadata(Path::new(card_path)).with_context(|| format!("stat {card_path}"))?;
        let rdev = meta.rdev();
        let card_major = (rdev >> 8) & 0xfff;
        let card_minor = (rdev & 0xff) | ((rdev >> 12) & 0xfff00);

        Ok(Self {
            conn,
            session_path,
            seat_path,
            session_id,
            card_major,
            card_minor,
        })
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// Switch the seat to another VT without needing `/dev/tty0` access.
    pub fn switch_vt(&self, vt: u32) -> Result<()> {
        self.conn
            .call_method(
                Some(LOGIND),
                self.seat_path.as_str(),
                Some("org.freedesktop.login1.Seat"),
                "SwitchTo",
                &(vt,),
            )
            .context("Seat.SwitchTo")?;
        Ok(())
    }

    /// Ask logind for the DRM device. Returns `(fd, paused)`.
    pub fn take_card(&self, card_path: &str) -> Result<(RawOwnedFd, bool)> {
        let (major, minor) = (self.card_major as u32, self.card_minor as u32);
        let reply = self
            .conn
            .call_method(
                Some(LOGIND),
                self.session_path.as_str(),
                Some(SESSION_IFACE),
                "TakeDevice",
                &(major, minor),
            )
            .or_else(|err| {
                eprintln!("[logind] TakeDevice(major,minor): {err}");
                // systemd < 257 takes the device node path instead.
                self.conn.call_method(
                    Some(LOGIND),
                    self.session_path.as_str(),
                    Some(SESSION_IFACE),
                    "TakeDevice",
                    &(card_path,),
                )
            })
            .context("Session.TakeDevice")?;
        let body = reply.body();
        let (fd, paused): (OwnedFd, bool) = body.deserialize()?;
        Ok((fd.into(), paused))
    }

    /// Start the logind signal listener; events arrive on `tx`.
    pub fn spawn_listener(&self, tx: Sender<SessionEvent>) {
        let conn = self.conn.clone();
        let (card_major, card_minor) = (self.card_major, self.card_minor);

        thread::spawn(move || {
            let rule = match session_rule() {
                Ok(rule) => rule,
                Err(err) => {
                    eprintln!("[logind] match rule: {err}");
                    let _ = tx.send(SessionEvent::Disconnect);
                    return;
                }
            };
            let mut iter = match MessageIterator::for_match_rule(rule, &conn, Some(32)) {
                Ok(iter) => iter,
                Err(err) => {
                    eprintln!("[logind] signal stream: {err}");
                    let _ = tx.send(SessionEvent::Disconnect);
                    return;
                }
            };

            for msg in &mut iter {
                let Ok(msg) = msg else { break };
                let body = msg.body();
                let header = msg.header();
                let member = header.member().map(|m| m.as_str()).unwrap_or_default();
                match member {
                    "PauseDevice" => {
                        // systemd >= 257 sends (u major, u minor, s type);
                        // older versions prefix the session id string.
                        let parsed = body.deserialize::<(u32, u32, String)>().or_else(|_| {
                            body.deserialize::<(String, u32, u32, String)>()
                                .map(|(_, major, minor, kind)| (major, minor, kind))
                        });
                        let Ok((major, minor, kind)) = parsed else {
                            continue;
                        };
                        if major as u64 == card_major && minor as u64 == card_minor {
                            println!("[logind] PauseDevice ({kind})");
                            if tx.send(SessionEvent::Pause).is_err() {
                                break;
                            }
                        }
                    }
                    "ResumeDevice" => {
                        let parsed = body.deserialize::<(u32, u32, OwnedFd)>().or_else(|_| {
                            body.deserialize::<(String, u32, u32, OwnedFd)>()
                                .map(|(_, major, minor, fd)| (major, minor, fd))
                        });
                        let Ok((major, minor, fd)) = parsed else {
                            continue;
                        };
                        if major as u64 == card_major && minor as u64 == card_minor {
                            println!("[logind] ResumeDevice");
                            if tx.send(SessionEvent::Resume(fd.into())).is_err() {
                                break;
                            }
                        }
                    }
                    _ => {}
                }
            }

            let _ = tx.send(SessionEvent::Disconnect);
        });
    }
}

/// Session signals (PauseDevice / ResumeDevice / Lock / Unlock). Device
/// signals are unicast to the controller, and their argument layout depends
/// on the systemd version, so dispatch by member only.
fn session_rule() -> zbus::Result<MatchRule<'static>> {
    let builder = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(SESSION_IFACE)?;
    Ok(builder.build())
}

/// `_32` -> `2`: logind escapes object path elements with `_XX` hex bytes.
fn decode_session_id(path: &str) -> String {
    let last = path.rsplit('/').next().unwrap_or_default();
    let mut bytes = Vec::with_capacity(last.len());
    let mut chars = last.bytes();
    while let Some(byte) = chars.next() {
        if byte == b'_' {
            let hi = chars.next();
            let lo = chars.next();
            if let (Some(hi), Some(lo)) = (hi, lo)
                && let Ok(text) = std::str::from_utf8(&[hi, lo])
                && let Ok(value) = u8::from_str_radix(text, 16)
            {
                bytes.push(value);
                continue;
            }
        }
        bytes.push(byte);
    }
    String::from_utf8(bytes).unwrap_or_else(|_| last.to_string())
}
