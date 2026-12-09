//! One explicitly selected AES67 multicast stream, used as an LTC waveform.

use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddrV4, UdpSocket},
    sync::{Arc, Condvar, Mutex, atomic::{AtomicBool, Ordering}},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use super::{
    ltc::{LtcDecoder, QUIET_SAMPLE},
    ltc_state_recovery::{elapsed_frames, resolve_advance},
    timecode::{rate_disagrees, TimecodePosition, TimecodeRate, TimecodeState},
};

const SAMPLE_RATE: usize = 48_000;
const MAX_SAMPLES: usize = 480;
const SOCKET_READ_TIMEOUT: Duration = Duration::from_millis(5);
const SOCKET_RETRY_DELAY: Duration = Duration::from_millis(250);
const SOCKET_MAX_RETRY_DELAY: Duration = Duration::from_secs(2);
const RTP_TIMEOUT: Duration = Duration::from_millis(50);
const FRAME_TIMEOUT: Duration = Duration::from_millis(125);
const QUIET_SAMPLES: usize = SAMPLE_RATE * 15 / 1000;
const LOCK_FRAMES: u8 = 3;
const RECOVERY_WINDOW: Duration = Duration::from_secs(2);
const RECOVERY_BIT_PERIODS: u64 = 480;

#[derive(Deserialize)]
pub struct StreamDescriptor {
    interface: String,
    group: Ipv4Addr,
    port: u16,
    payload_type: u8,
    sender: Ipv4Addr,
    #[serde(default)]
    auto_recover: bool,
    #[serde(default)]
    pub(crate) restore_on_off: bool,
}

impl StreamDescriptor {
    fn validate(&self) -> Result<(), String> {
        if self.interface.trim().is_empty() {
            return Err("Enter the receiving interface name or its local IPv4 address.".into());
        }
        if !self.group.is_multicast() || self.port == 0 {
            return Err("Enter an IPv4 multicast group and a non-zero RTP port.".into());
        }
        if !(96..=127).contains(&self.payload_type) {
            return Err("Enter the stream's dynamic RTP payload type (96–127).".into());
        }
        if self.sender.is_unspecified() || self.sender.is_multicast() || self.sender.is_broadcast()
        {
            return Err("Enter the sender's unicast IPv4 address.".into());
        }
        Ok(())
    }
}

struct OpenSocketError {
    message: String,
    retryable: bool,
}

fn is_network_interruption(kind: io::ErrorKind) -> bool {
    matches!(
        kind,
        io::ErrorKind::NetworkDown
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::HostUnreachable
            | io::ErrorKind::AddrNotAvailable
            | io::ErrorKind::NotConnected
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
    )
}

#[cfg(target_os = "macos")]
fn open_socket(descriptor: &StreamDescriptor) -> Result<UdpSocket, OpenSocketError> {
    use socket2::{Domain, Socket, Type};

    let selector = descriptor.interface.trim();
    let address = selector.parse::<Ipv4Addr>().ok();
    let interfaces = wing_transport::local_ipv4_interfaces();
    let matching: Vec<_> = interfaces
        .iter()
        .filter(|entry| address.map_or(entry.name == selector, |ip| entry.address == ip))
        .collect();
    let [interface] = matching.as_slice() else {
        let missing = matching.is_empty();
        return Err(OpenSocketError {
            message: if missing {
                "The selected network interface has no active IPv4 address."
            } else {
                "The interface selection is ambiguous. Enter a unique local IPv4 address."
            }
            .into(),
            retryable: missing,
        });
    };

    let socket = Socket::new(Domain::IPV4, Type::DGRAM, None)
        .map_err(|error| socket_error("create the UDP socket", error))?;
    socket
        .set_reuse_address(true)
        .and_then(|_| socket.set_reuse_port(true))
        .map_err(|error| socket_error("allow the multicast port to be shared", error))?;
    // Darwin filters membership by both ingress interface and group. Binding the group
    // also excludes unrelated unicast traffic directed to the same port.
    socket
        .bind(&SocketAddrV4::new(descriptor.group, descriptor.port).into())
        .map_err(|error| socket_error("bind the multicast RTP port", error))?;
    socket
        .join_multicast_v4(&descriptor.group, &interface.address)
        .map_err(|error| {
            socket_error("join the multicast group on the selected interface", error)
        })?;
    socket
        .set_read_timeout(Some(SOCKET_READ_TIMEOUT))
        .map_err(|error| socket_error("set the receive timeout", error))?;
    Ok(socket.into())
}

#[cfg(not(target_os = "macos"))]
fn open_socket(_: &StreamDescriptor) -> Result<UdpSocket, OpenSocketError> {
    Err(OpenSocketError {
        message: "AES67 LTC reception is available on macOS.".into(),
        retryable: false,
    })
}

#[cfg(target_os = "macos")]
fn socket_error(action: &str, error: io::Error) -> OpenSocketError {
    OpenSocketError {
        message: format!("Could not {action} for AES67 LTC ({error})."),
        retryable: is_network_interruption(error.kind())
            || error.kind() == io::ErrorKind::Interrupted,
    }
}

struct Packet<'a> {
    sequence: u16,
    timestamp: u32,
    ssrc: u32,
    payload: &'a [u8],
}

impl<'a> Packet<'a> {
    // RFC 3550 §5.1 and §5.3.1: version, CSRCs, extension words and padding.
    fn parse(bytes: &'a [u8], payload_type: u8) -> Option<Self> {
        let header = bytes.get(..12)?;
        if header[0] >> 6 != 2 || header[1] & 0x7f != payload_type {
            return None;
        }
        let mut payload = bytes.get(12 + usize::from(header[0] & 0x0f) * 4..)?;
        if header[0] & 0x10 != 0 {
            let words = u16::from_be_bytes(payload.get(2..4)?.try_into().ok()?);
            payload = payload.get(4 + usize::from(words) * 4..)?;
        }
        if header[0] & 0x20 != 0 {
            let padding = usize::from(*payload.last()?);
            if padding == 0 {
                return None;
            }
            payload = payload.get(..payload.len().checked_sub(padding)?)?;
        }
        if payload.is_empty() || payload.len() > MAX_SAMPLES * 3 || payload.len() % 3 != 0 {
            return None;
        }
        Some(Self {
            sequence: u16::from_be_bytes([header[2], header[3]]),
            timestamp: u32::from_be_bytes(header[4..8].try_into().ok()?),
            ssrc: u32::from_be_bytes(header[8..12].try_into().ok()?),
            payload,
        })
    }

    fn samples(&self, out: &mut [f32; MAX_SAMPLES]) -> usize {
        // RFC 3190 §4: signed, MSB first, oldest sample first. Shift into i32 for sign extension.
        for (src, dst) in self.payload.chunks_exact(3).zip(out) {
            *dst = i32::from_be_bytes([src[0], src[1], src[2], 0]) as f32 / 2_147_483_648.0;
        }
        self.payload.len() / 3
    }
}

struct RtpContinuity {
    ssrc: u32,
    next_sequence: u16,
    next_timestamp: u32,
    last_packet: Instant,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct SocketEpoch {
    pub(crate) generation: u64,
    connection: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ReceiverStatus {
    pub open: bool,
    reconnecting: bool,
    pub(crate) socket_epoch: SocketEpoch,
    receiving: bool,
    locked: bool,
    armed: bool,
    recovering: bool,
    restoring: bool,
    last_recovery_ms: Option<u64>,
    position: Option<String>,
    measured_fps: Option<f32>,
    packets: u64,
    lost_packets: u64,
    discarded_packets: u64,
    reason: Option<String>,
}

#[derive(Clone, Copy)]
struct FrameStamp {
    position: TimecodePosition,
    at: Instant,
    ssrc: u32,
    timestamp: u32,
}

impl FrameStamp {
    fn follows(self, before: Self, fps: f32) -> bool {
        self.sample_phase_follows(before, fps, RECOVERY_WINDOW)
    }

    fn state_recovery_advance(self, before: Self, fps: f32) -> Option<i64> {
        let advance = elapsed_frames(before.position, self.position, self.at.checked_duration_since(before.at)?, fps)?;
        if self.ssrc == before.ssrc {
            let residue = i64::from(self.timestamp.wrapping_sub(before.timestamp));
            let samples_per_frame = SAMPLE_RATE as f64 / f64::from(fps);
            resolve_advance(residue, 1_i64 << 32, advance as f64 * samples_per_frame, samples_per_frame / 2.0)?;
        }
        Some(advance)
    }

    fn sample_phase_follows(self, before: Self, fps: f32, window: Duration) -> bool {
        let rate = self.position.rate;
        if self.ssrc != before.ssrc
            || rate != before.position.rate
            || self.position.drop_frame != before.position.drop_frame
            || self.at.duration_since(before.at) > window
        {
            return false;
        }
        let samples = self.timestamp.wrapping_sub(before.timestamp);
        if samples == 0 || u64::from(samples) > SAMPLE_RATE as u64 * window.as_secs() {
            return false;
        }
        let day = TimecodePosition::frames_in_a_day(rate, self.position.drop_frame);
        let frames = (self.position.to_frames() - before.position.to_frames()).rem_euclid(day);
        // Timestamp the decoded sync sample in the RTP media clock, regardless of packet size.
        let expected = f64::from(samples) * f64::from(fps) / SAMPLE_RATE as f64;
        frames > 0 && (expected - frames as f64).abs() <= 0.5
    }
}

struct Recovery {
    before: FrameStamp,
    verified: Option<(FrameStamp, i64)>,
    started: Instant,
    measured_fps: f32,
    ignored_initial_frame: bool,
    ignored_initial_numbering: bool,
    cue_revision: u64,
    macro_revision: u64,
    state_restore: Option<Arc<AtomicBool>>,
}

impl Recovery {
    fn advance_to(&self, frame: FrameStamp) -> Option<i64> {
        // After the new lock, continuous frames extend the proof while OSC is
        // still down. The projection still starts at the original outage.
        let (anchor, advance) = self.verified.unwrap_or((self.before, 0));
        advance.checked_add(frame.state_recovery_advance(anchor, self.measured_fps)?)
    }
}

#[derive(Clone, Copy)]
enum Loss {
    Gap,
    Network,
    RequireArm,
}

pub(crate) type ControlCarrier = Arc<dyn Fn() -> bool + Send + Sync>;

struct Receiver {
    clock: Arc<TimecodeState>,
    generation: u64,
    rate: TimecodeRate,
    status: ReceiverStatus,
    rtp: Option<RtpContinuity>,
    decoder: LtcDecoder,
    decoded: Vec<(TimecodePosition, usize)>,
    latest: Option<FrameStamp>,
    ssrc_before_disarm: Option<u32>,
    auto_recover: bool,
    restore_on_off: bool,
    console_session: Option<u64>,
    control_carrier: Option<ControlCarrier>,
    control_was_ready: bool,
    recovery: Option<Recovery>,
    reacquiring_lock: bool,
    advancing_frames: u8,
    quiet_samples: usize,
}

impl Receiver {
    fn new(
        clock: Arc<TimecodeState>,
        generation: u64,
        rate: TimecodeRate,
        auto_recover: bool,
    ) -> Self {
        Self {
            clock,
            generation,
            rate,
            status: ReceiverStatus {
                open: true,
                socket_epoch: SocketEpoch {
                    generation,
                    connection: 0,
                },
                ..ReceiverStatus::default()
            },
            rtp: None,
            decoder: LtcDecoder::strict(SAMPLE_RATE as f32, rate),
            decoded: Vec::new(),
            latest: None,
            ssrc_before_disarm: None,
            auto_recover,
            restore_on_off: false,
            console_session: None,
            control_carrier: None,
            control_was_ready: true,
            recovery: None,
            reacquiring_lock: false,
            advancing_frames: 0,
            quiet_samples: 0,
        }
    }

    fn disarm(&mut self) {
        self.invalidate_arm_intent();
        self.cancel_recovery();
        let _ = self.stop_following();
    }

    fn invalidate_arm_intent(&mut self) {
        self.status.socket_epoch.connection = self.status.socket_epoch.connection.wrapping_add(1);
    }

    fn cancel_recovery(&mut self) {
        if let Some(cancel) = self.recovery.take().and_then(|state| state.state_restore) {
            cancel.store(true, Ordering::SeqCst);
        }
        self.status.recovering = false;
        self.status.restoring = false;
    }

    fn stop_following(&mut self) -> Option<(u64, u64)> {
        if !std::mem::take(&mut self.status.armed) {
            return None;
        }
        self.ssrc_before_disarm = self.latest.map(|frame| frame.ssrc);
        self.clock.lose_aes67_ltc(self.generation)
    }

    fn begin_recovery(&mut self, now: Instant, revisions: Option<(u64, u64)>, restore_state: bool) {
        self.recovery = self.latest.zip(self.status.measured_fps).zip(revisions)
            .map(|((before, measured_fps), (cue_revision, macro_revision))| Recovery {
                before,
                verified: None,
                started: now,
                measured_fps,
                ignored_initial_frame: false,
                ignored_initial_numbering: false,
                cue_revision,
                macro_revision,
                state_restore: restore_state.then(|| Arc::new(AtomicBool::new(false))),
            });
        self.status.recovering = self.recovery.is_some();
    }

    fn interrupt_console(&mut self, now: Instant) {
        if !self.status.armed {
            self.invalidate_recovery_ticket();
            return;
        }
        let revisions = self.stop_following();
        self.begin_recovery(now, revisions, true);
        self.status.restoring = self.status.locked && self.status.recovering;
        self.status.reason = Some("WING control was interrupted. Waiting to restore state.".into());
    }

    fn invalidate_recovery_ticket(&mut self) {
        if let Some(cancel) = self.recovery.as_mut().and_then(|state| state.state_restore.as_mut()) {
            cancel.store(true, Ordering::SeqCst);
            *cancel = Arc::new(AtomicBool::new(false));
        }
    }

    fn observe_control_carrier(&mut self, now: Instant) -> bool {
        let ready = self.control_carrier.as_ref().is_none_or(|active| active());
        let lost = std::mem::replace(&mut self.control_was_ready, ready) && !ready;
        if lost {
            self.invalidate_arm_intent();
            self.interrupt_console(now);
        }
        ready
    }

    fn lose_lock(&mut self, reason: &str, loss: Loss, now: Instant) {
        let was_armed = self.status.armed;
        if self.status.locked {
            self.invalidate_arm_intent();
        }
        self.reacquiring_lock = !matches!(loss, Loss::RequireArm)
            && (self.reacquiring_lock || self.status.locked);
        let revisions = self.stop_following();
        let restore_state = self.restore_on_off && matches!(loss, Loss::Network);
        match loss {
            Loss::RequireArm => self.cancel_recovery(),
            Loss::Gap | Loss::Network if was_armed &&
                (self.auto_recover || restore_state) => {
                self.begin_recovery(now, revisions, restore_state);
            }
            Loss::Gap | Loss::Network => {
                if self.status.restoring {
                    self.invalidate_recovery_ticket();
                }
            }
        }
        self.status.restoring = false;
        self.status.locked = false;
        self.status.position = None;
        self.status.measured_fps = None;
        self.status.reason = Some(reason.into());
        self.latest = None;
        self.advancing_frames = 0;
        self.quiet_samples = 0;
        self.decoder = LtcDecoder::strict(SAMPLE_RATE as f32, self.rate);
    }

    fn expire(&mut self, now: Instant) {
        if self
            .recovery
            .as_ref()
            .is_some_and(|resume| resume.state_restore.is_none() && now.duration_since(resume.before.at) > RECOVERY_WINDOW)
        {
            self.cancel_recovery();
            self.status.locked = false;
            self.status.reason =
                Some("The AES67 recovery window expired. Arm again after LTC locks.".into());
        }
        if self
            .rtp
            .as_ref()
            .is_some_and(|rtp| now.duration_since(rtp.last_packet) >= RTP_TIMEOUT)
        {
            self.rtp = None;
            self.status.receiving = false;
            self.lose_lock("RTP packets stopped arriving.", Loss::Network, now);
        } else if self
            .latest
            .is_some_and(|frame| now.duration_since(frame.at) >= FRAME_TIMEOUT)
        {
            self.lose_lock("Valid LTC frames stopped arriving.", Loss::Gap, now);
        }
    }

    fn receive(&mut self, packet: Packet<'_>, now: Instant) {
        self.expire(now);
        if self
            .recovery
            .as_ref()
            .is_some_and(|resume| resume.state_restore.is_none() && packet.ssrc != resume.before.ssrc)
        {
            self.lose_lock(
                "RTP sender identity changed. Arm again after LTC locks.",
                Loss::RequireArm,
                now,
            );
        }
        if let Some(previous) = &self.rtp {
            let ahead = packet.sequence.wrapping_sub(previous.next_sequence);
            if packet.ssrc != previous.ssrc {
                self.status.discarded_packets += 1;
                if self.latest.is_some() {
                    self.lose_lock(
                        "RTP sender identity changed. Arm again after LTC locks.",
                        Loss::RequireArm,
                        now,
                    );
                }
                return;
            }
            if ahead >= 0x8000 {
                // Duplicate or out of order. An already declared gap cannot be filled retroactively.
                self.status.discarded_packets += 1;
                return;
            }
            if ahead != 0 {
                self.status.lost_packets += u64::from(ahead);
                let missing_samples = packet.timestamp.wrapping_sub(previous.next_timestamp);
                let minimum = u32::from(ahead);
                let plausible = (minimum..=minimum * MAX_SAMPLES as u32).contains(&missing_samples);
                let loss = if plausible {
                    Loss::Network
                } else {
                    Loss::RequireArm
                };
                self.lose_lock("RTP packet loss or reordering broke continuity.", loss, now);
            } else if packet.timestamp != previous.next_timestamp {
                self.lose_lock("The RTP sample timestamp jumped.", Loss::RequireArm, now);
            }
        }

        let mut samples = [0.0; MAX_SAMPLES];
        let count = packet.samples(&mut samples);
        self.rtp = Some(RtpContinuity {
            ssrc: packet.ssrc,
            next_sequence: packet.sequence.wrapping_add(1),
            next_timestamp: packet.timestamp.wrapping_add(count as u32),
            last_packet: now,
        });
        self.status.packets += 1;
        self.status.receiving = true;
        self.consume_samples(&samples[..count], packet.timestamp, now);
    }

    fn consume_samples(&mut self, samples: &[f32], packet_timestamp: u32, now: Instant) {
        // Find sustained near-zero PCM even if the sender continues sending intact RTP.
        for sample in samples {
            if sample.abs() >= QUIET_SAMPLE {
                self.quiet_samples = 0;
            } else {
                self.quiet_samples += 1;
                if self.quiet_samples == QUIET_SAMPLES {
                    self.lose_lock("The RTP audio went silent.", Loss::Gap, now);
                    self.quiet_samples = QUIET_SAMPLES;
                    return;
                }
                self.quiet_samples = self.quiet_samples.min(QUIET_SAMPLES);
            }
        }
        let mut decoded = std::mem::take(&mut self.decoded);
        decoded.clear();
        self.decoder.feed_indexed(samples, self.rate, |position, index| {
            decoded.push((position, index));
        });
        // The warm lock still uses freshly decoded timing from this decoder.
        // Timeline and console proof remain separate requirements for rearming.
        self.status.measured_fps = if self.status.armed || self.reacquiring_lock {
            self.decoder.measured_fps_after(RECOVERY_BIT_PERIODS)
        } else {
            self.decoder.measured_fps()
        };
        if self
            .status
            .measured_fps
            .is_some_and(|fps| rate_disagrees(self.rate, fps))
        {
            self.lose_lock(
                "The LTC bit timing disagrees with the selected frame rate.",
                Loss::RequireArm,
                now,
            );
        } else {
            for (position, index) in decoded.iter().copied() {
                let timestamp = packet_timestamp.wrapping_add(index as u32);
                if !self.observe_position(position, timestamp, now) {
                    break;
                }
            }
        }
        self.decoded = decoded;
    }

    fn observe_position(&mut self, position: TimecodePosition, timestamp: u32, now: Instant) -> bool {
        if let Some(previous) = self.latest {
            let next = TimecodePosition::from_frames(
                previous.position.to_frames() + 1,
                self.rate,
                position.drop_frame,
            );
            if position != next {
                // A restart may yield a provisional sync immediately before the first
                // complete frame. The old guard discarded the entire recovery on that
                // one duplicate in the captured cable cut, before cadence was measured.
                let can_rebase_acquisition = !self.status.locked && self.status.measured_fps.is_none()
                    && self.advancing_frames <= 2 && self.recovery.as_mut().is_some_and(|state| {
                        if state.state_restore.is_none() || state.ignored_initial_numbering {
                            return false;
                        }
                        state.ignored_initial_numbering = true;
                        true
                    });
                if !can_rebase_acquisition {
                    self.lose_lock(
                        "The LTC position jumped, repeated or moved backwards.",
                        Loss::RequireArm,
                        now,
                    );
                    return false;
                }
                self.latest = None;
                self.advancing_frames = 0;
            }
        }
        let Some(rtp) = &self.rtp else {
            return false;
        };
        let frame = FrameStamp {
            position,
            at: now,
            ssrc: rtp.ssrc,
            timestamp,
        };
        // A directly attached adapter can lose carrier while the OSC session
        // still says Live. Close the cue gate before publishing this frame,
        // leaving the prior frame as the start of the reconciliation window.
        if self.status.armed || self.status.recovering {
            self.observe_control_carrier(now);
        }
        let mut verified_advance = None;
        if let Some(resume) = self.recovery.as_mut() {
            let same_timeline = if resume.state_restore.is_some() {
                verified_advance = resume.advance_to(frame);
                verified_advance.is_some()
            } else {
                frame.follows(resume.before, resume.measured_fps)
            };
            if !same_timeline {
                if self.latest.is_none() && !resume.ignored_initial_frame {
                    // Entering in the middle of a frame can yield one tentative label
                    // before the next complete sync. It must not become a crossing anchor.
                    resume.ignored_initial_frame = true;
                    return true;
                }
                self.cancel_recovery();
                self.status.reason =
                    Some("LTC returned on a different timeline. Arm again after LTC locks.".into());
            }
        }
        self.latest = Some(frame);
        self.status.position = Some(position.describe());
        self.advancing_frames = self.advancing_frames.saturating_add(1);
        if !self.status.locked && self.advancing_frames >= LOCK_FRAMES && self.status.measured_fps.is_some() {
            self.status.locked = true;
            self.status.reason = None;
        }
        if self.status.armed {
            self.clock.accept_aes67_ltc(self.generation, position, now);
        } else if self.status.locked {
            if let Some((state, advance)) = self.recovery.as_mut().zip(verified_advance) {
                state.verified = Some((frame, advance));
                self.status.restoring = true;
            } else {
                self.resume(frame);
            }
        }
        true
    }

    fn arm_at_socket(
        &mut self,
        epoch: Option<SocketEpoch>,
        now: Instant,
    ) -> Result<(), String> {
        if epoch != Some(self.status.socket_epoch) {
            return Err(
                "The AES67 lock or arm state changed. Wait for LTC lock and press Arm again.".into(),
            );
        }
        self.arm(now)
    }

    fn arm(&mut self, now: Instant) -> Result<(), String> {
        self.expire(now);
        if !self.observe_control_carrier(now) {
            return Err("Wait for the WING control link before arming AES67 cues.".into());
        }
        if self.status.armed {
            return Ok(());
        }
        let Some(frame) = self
            .latest
            .filter(|_| self.status.open && self.status.locked)
        else {
            return Err("Wait for a continuous LTC signal before arming AES67 cues.".into());
        };
        self.cancel_recovery();
        self.follow_from(frame, now)
    }

    fn follow_from(&mut self, frame: FrameStamp, now: Instant) -> Result<(), String> {
        // The current frame establishes the crossing baseline. The next frame is the first eligible crossing.
        self.clock
            .arm_aes67_ltc(self.generation, self.ssrc_before_disarm == Some(frame.ssrc), frame.position, now)
            .ok_or("The AES67 input no longer owns the timecode clock.")?;
        self.status.armed = true;
        self.status.reason = None;
        Ok(())
    }

    fn resume(&mut self, frame: FrameStamp) {
        let Some(recovery) = self.recovery.take() else {
            return;
        };
        self.status.recovering = false;
        let speed_matches = self.status.measured_fps.is_some_and(|fps| {
            (fps - recovery.measured_fps).abs() <= recovery.measured_fps * 0.005
        });
        if !speed_matches || !frame.follows(recovery.before, recovery.measured_fps) {
            self.status.locked = false;
            self.status.reason =
                Some("LTC returned on a different timeline. Arm again after LTC locks.".into());
            return;
        }
        if let Err(reason) = self.clock.resume_aes67_ltc(
            self.generation,
            (recovery.cue_revision, recovery.macro_revision),
            frame.position,
            frame.at,
        ) {
            self.status.reason = Some(reason.into());
            return;
        }
        self.status.armed = true;
        self.status.last_recovery_ms = Some(frame.at.duration_since(recovery.started).as_millis() as u64);
    }

    fn socket_failed(&mut self, error: io::Error, now: Instant) -> bool {
        let retry = is_network_interruption(error.kind());
        let reason = if retry {
            format!(
                "AES67 network reception was interrupted ({error}). Reconnecting the selected input."
            )
        } else {
            format!("AES67 reception stopped ({error}). Stop the input before reopening it.")
        };
        // Retire crossings even on a retryable socket fault. The opt-in state recovery
        // still needs fresh LTC and a confirmed console transaction to open the gate.
        self.lose_lock(&reason, if retry && self.restore_on_off { Loss::Network } else { Loss::RequireArm }, now);
        self.rtp = None;
        self.status.receiving = false;
        self.status.open = false;
        self.status.reconnecting = retry;
        if retry {
            self.invalidate_arm_intent();
        }
        retry
    }
}

struct ListeningSession {
    receiver: Mutex<Receiver>,
    retry_wake: Condvar,
}

#[derive(Default)]
pub struct Aes67Input {
    lifecycle: Mutex<Option<Arc<ListeningSession>>>,
    generation: std::sync::atomic::AtomicU64,
}

#[derive(Clone)]
pub(crate) struct StateRecoveryTicket {
    pub(crate) clock: Arc<TimecodeState>,
    pub(crate) generation: u64,
    pub(crate) revisions: (u64, u64),
    pub(crate) before: TimecodePosition,
    pub(crate) failure_anchor: Instant,
    pub(crate) through: TimecodePosition,
    pub(crate) advance: i64,
    pub(crate) cancel: Arc<AtomicBool>,
}

impl Aes67Input {
    pub fn start(
        &self,
        enabled: impl FnOnce() -> bool,
        descriptor: StreamDescriptor,
        rate: TimecodeRate,
        clock: Arc<TimecodeState>,
        control_carrier: Option<ControlCarrier>,
    ) -> Result<ReceiverStatus, String> {
        let mut active = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        if active.is_some() {
            return Err("Stop the AES67 LTC receiver before opening another stream.".into());
        }
        if !enabled() {
            return Err(
                "Switch on MIDI, Inter-app OSC and timecode before listening for AES67 LTC.".into(),
            );
        }
        descriptor.validate()?;
        let socket = open_socket(&descriptor).map_err(|error| error.message)?;
        let generation = self
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1;
        clock.activate_aes67_ltc(generation)?;
        let mut receiver = Receiver::new(
            Arc::clone(&clock),
            generation,
            rate,
            descriptor.auto_recover,
        );
        receiver.restore_on_off = descriptor.restore_on_off;
        receiver.control_carrier = control_carrier;
        let status = receiver.status.clone();
        let session = Arc::new(ListeningSession {
            receiver: Mutex::new(receiver),
            retry_wake: Condvar::new(),
        });
        let worker = Arc::clone(&session);
        let spawn = std::thread::Builder::new()
            .name("aes67-ltc".into())
            .spawn(move || receive_loop(socket, descriptor, worker));
        if let Err(error) = spawn {
            clock.retire_aes67_ltc(generation);
            return Err(format!("Could not start the AES67 LTC receiver ({error})."));
        }
        *active = Some(session);
        Ok(status)
    }

    pub(crate) fn observe_console(&self, receiver_generation: u64, console_session: Option<u64>) -> bool {
        let active = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        let Some(session) = active.as_ref() else { return false; };
        let mut receiver = session.receiver.lock().unwrap_or_else(|e| e.into_inner());
        if receiver.generation != receiver_generation || !receiver.restore_on_off { return false; }
        if receiver.recovery.as_ref().is_some_and(|state| state.state_restore.is_some()
            && receiver.clock.aes67_recovery_revisions(receiver.generation)
                != Some((state.cue_revision, state.macro_revision)))
        {
            receiver.cancel_recovery();
            receiver.status.reason = Some("The cue list or macro library changed during recovery.".into());
        }
        let now = Instant::now();
        if receiver.observe_control_carrier(now) && receiver.console_session.is_some()
            && receiver.console_session != console_session
        {
            receiver.interrupt_console(now);
        }
        receiver.console_session = console_session;
        receiver.status.open || receiver.status.reconnecting
    }

    pub(crate) fn recovery_ticket(&self) -> Option<StateRecoveryTicket> {
        let active = self.lifecycle.lock().ok()?;
        let receiver = active.as_ref()?.receiver.lock().ok()?;
        if !receiver.status.restoring || !receiver.status.locked { return None; }
        let state = receiver.recovery.as_ref()?;
        let (frame, advance) = state.verified?;
        if !receiver.status.measured_fps.is_some_and(|fps| (fps - state.measured_fps).abs() <= state.measured_fps * 0.005) {
            return None;
        }
        Some(StateRecoveryTicket {
            clock: receiver.clock.clone(), generation: receiver.generation,
            revisions: (state.cue_revision, state.macro_revision),
            before: state.before.position, failure_anchor: state.started, through: frame.position,
            advance,
            cancel: state.state_restore.as_ref()?.clone(),
        })
    }

    /// The listener and the transaction commit share this lock. The clock baseline
    /// advances to the latest *verified* frame and never crosses intervening orders.
    pub(crate) fn finish_state_recovery(
        &self,
        ticket: &StateRecoveryTicket,
        result: Result<(), &str>,
    ) -> Result<bool, String> {
        let active = self.lifecycle.lock().map_err(|_| "The AES67 listener is unavailable.")?;
        let Some(session) = active.as_ref() else { return Ok(false); };
        let mut receiver = session.receiver.lock().map_err(|_| "The AES67 listener is unavailable.")?;
        if !receiver.observe_control_carrier(Instant::now()) { return Ok(false); }
        let Some(recovery) = receiver.recovery.as_ref() else { return Ok(false); };
        if !recovery.state_restore.as_ref().is_some_and(|cancel| Arc::ptr_eq(cancel, &ticket.cancel))
        {
            return Ok(false);
        }
        if let Err(reason) = result {
            receiver.cancel_recovery();
            receiver.status.reason = Some(reason.to_string());
            return Ok(false);
        }
        if ticket.cancel.load(Ordering::SeqCst) { return Ok(false); }
        let Some((frame, advance)) = recovery.verified.filter(|_| receiver.status.locked && receiver.status.restoring) else {
            return Ok(false);
        };
        let later = receiver.clock.aes67_recovery_cues(
            ticket.generation, ticket.revisions.0, ticket.before, ticket.advance, advance, None,
        )?;
        if later.is_none_or(|cues| !cues.is_empty()) {
            return Ok(false);
        }
        receiver.clock.resume_aes67_after_state_recovery(
            ticket.generation, ticket.revisions, ticket.before, frame.position, advance, frame.at, &ticket.cancel,
        )?;
        receiver.status.last_recovery_ms = Some(frame.at.duration_since(recovery.started).as_millis() as u64);
        receiver.cancel_recovery();
        receiver.status.armed = true;
        receiver.status.reason = None;
        Ok(true)
    }

    pub fn status(&self) -> ReceiverStatus {
        let active = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        active
            .as_ref()
            .map(|session| {
                session
                    .receiver
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .status
                    .clone()
            })
            .unwrap_or_default()
    }

    pub fn set_armed(
        &self,
        armed: bool,
        epoch: Option<SocketEpoch>,
    ) -> Result<ReceiverStatus, String> {
        let active = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        let session = active
            .as_ref()
            .ok_or("Listen for AES67 LTC before arming cues.")?;
        let mut receiver = session.receiver.lock().unwrap_or_else(|e| e.into_inner());
        if armed {
            receiver.arm_at_socket(epoch, Instant::now())?;
        } else {
            receiver.disarm();
        }
        Ok(receiver.status.clone())
    }

    pub fn stop(&self) {
        let mut active = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(session) = active.take() {
            let mut receiver = session.receiver.lock().unwrap_or_else(|e| e.into_inner());
            // The decode path shares this lock, and the reconnect worker checks it again after opening a socket.
            receiver.cancel_recovery();
            receiver.status.open = false;
            receiver.status.reconnecting = false;
            receiver.clock.retire_aes67_ltc(receiver.generation);
            session.retry_wake.notify_one();
        }
    }
}

impl Drop for Aes67Input {
    fn drop(&mut self) {
        self.stop();
    }
}

fn receive_loop(mut socket: UdpSocket, descriptor: StreamDescriptor, session: Arc<ListeningSession>) {
    let mut previous_packet_count = 0;
    let mut delay = SOCKET_RETRY_DELAY;
    while let Some(packets) = receive_socket(&socket, &descriptor, &session.receiver) {
        drop(socket);
        // Joining multicast does not prove that the new socket can receive this stream.
        if packets != previous_packet_count {
            delay = SOCKET_RETRY_DELAY;
            previous_packet_count = packets;
        }
        let Some(reopened) = reopen_socket(&session, &mut delay, || open_socket(&descriptor)) else {
            return;
        };
        socket = reopened;
    }
}

fn reopen_socket<T>(
    session: &ListeningSession,
    delay: &mut Duration,
    mut open: impl FnMut() -> Result<T, OpenSocketError>,
) -> Option<T> {
    loop {
        let receiver = session.receiver.lock().unwrap_or_else(|e| e.into_inner());
        let (receiver, _) = session
            .retry_wake
            .wait_timeout_while(receiver, *delay, |receiver| receiver.status.reconnecting)
            .unwrap_or_else(|e| e.into_inner());
        if !receiver.status.reconnecting {
            return None;
        }
        // Interface lookup and socket creation must leave Stop free to cancel this listener.
        drop(receiver);
        let result = open();
        *delay = (*delay * 2).min(SOCKET_MAX_RETRY_DELAY);
        let mut receiver = session.receiver.lock().unwrap_or_else(|e| e.into_inner());
        if !receiver.status.reconnecting {
            return None;
        }
        match result {
            Ok(socket) => {
                receiver.status.open = true;
                receiver.status.reconnecting = false;
                // Let the panel derive its waiting state from RTP reception and LTC lock.
                receiver.status.reason = None;
                return Some(socket);
            }
            Err(error) if error.retryable => {
                receiver.status.reason = Some(format!(
                    "AES67 reconnection is waiting. {}",
                    error.message
                ));
            }
            Err(error) => {
                receiver.status.reconnecting = false;
                receiver.status.reason = Some(format!(
                    "{} Stop the input before reopening it.",
                    error.message
                ));
                return None;
            }
        }
    }
}

/// Reports the accepted packet count when the session should replace its failed socket.
fn receive_socket(
    socket: &UdpSocket,
    descriptor: &StreamDescriptor,
    state: &Mutex<Receiver>,
) -> Option<u64> {
    // One IPv4 UDP datagram fits even with RTP extensions or padding. Never parse truncated input.
    let mut buffer = [0; 65_507];
    loop {
        let read = socket.recv_from(&mut buffer);
        let mut receiver = state.lock().unwrap_or_else(|e| e.into_inner());
        if !receiver.status.open {
            return None;
        }
        let now = Instant::now();
        match read {
            Ok((length, sender)) => {
                if sender.ip() == IpAddr::V4(descriptor.sender) {
                    if let Some(packet) = Packet::parse(&buffer[..length], descriptor.payload_type)
                    {
                        receiver.receive(packet, now);
                        continue;
                    }
                    receiver.status.discarded_packets += 1;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => {
                return receiver.socket_failed(error, now).then_some(receiver.status.packets);
            }
        }
        receiver.expire(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ltc,
        timecode::{CueEvent, CueRepeat, TimecodeCue},
    };

    const PT: u8 = 96;
    const RATE: TimecodeRate = TimecodeRate::Fps30;
    const GENERATION: u64 = 7;

    fn at(frame: i64) -> TimecodePosition {
        TimecodePosition::from_frames(frame, RATE, false)
    }

    fn cue(id: &str, frame: i64) -> TimecodeCue {
        serde_json::from_value(serde_json::json!({
            "id": id, "at": at(frame), "macro_index": 0, "repeat": CueRepeat::Show
        }))
        .unwrap()
    }

    fn receiver() -> Receiver {
        let clock = Arc::new(TimecodeState::default());
        clock.activate_aes67_ltc(GENERATION).unwrap();
        Receiver::new(clock, GENERATION, RATE, false)
    }

    fn header(sequence: u16, timestamp: u32, ssrc: u32) -> Vec<u8> {
        let mut bytes = vec![0x80, PT];
        bytes.extend(sequence.to_be_bytes());
        bytes.extend(timestamp.to_be_bytes());
        bytes.extend(ssrc.to_be_bytes());
        bytes
    }

    #[test]
    fn parses_rtp_fields_and_signed_big_endian_samples() {
        let mut bytes = header(0x1234, 0x5678_9abc, 0x0102_0304);
        bytes[0] |= 0x31; // Padding, extension, one CSRC.
        bytes[1] |= 0x80; // Marker does not change payload type.
        bytes.extend([0, 0, 0, 9, 0xbe, 0xde, 0, 1, 0xaa, 0, 0, 0]);
        bytes.extend([0x80, 0, 0, 0xff, 0xff, 0xff, 0, 0, 0, 0x7f, 0xff, 0xff]);
        bytes.extend([0, 2]);
        let packet = Packet::parse(&bytes, PT).unwrap();
        assert_eq!(
            (packet.sequence, packet.timestamp, packet.ssrc),
            (0x1234, 0x5678_9abc, 0x0102_0304)
        );
        let mut samples = [0.0; MAX_SAMPLES];
        assert_eq!(packet.samples(&mut samples), 4);
        assert_eq!(
            samples[..4],
            [-1.0, -1.0 / 8_388_608.0, 0.0, 1.0 - 1.0 / 8_388_608.0]
        );

        assert!(Packet::parse(&bytes, PT + 1).is_none());
        for truncated in 0..24 {
            assert!(Packet::parse(&bytes[..truncated], PT).is_none());
        }
        let last = bytes.len() - 1;
        bytes[last] = 0;
        assert!(
            Packet::parse(&bytes, PT).is_none(),
            "padding needs a non-zero count"
        );
        bytes[last] = 250;
        assert!(
            Packet::parse(&bytes, PT).is_none(),
            "padding must fit inside the payload"
        );
        bytes[0] = 0x40;
        assert!(
            Packet::parse(&bytes, PT).is_none(),
            "only RTP version 2 is accepted"
        );
        bytes[0] = 0x80;
        bytes.resize(157, 0);
        assert!(
            Packet::parse(&bytes, PT).is_none(),
            "L24 requires whole samples"
        );
    }

    struct Stream {
        sequence: u16,
        timestamp: u32,
        ssrc: u32,
        now: Instant,
    }

    impl Stream {
        fn new() -> Self {
            Self {
                sequence: u16::MAX - 2,
                timestamp: u32::MAX - 120,
                ssrc: 17,
                now: Instant::now(),
            }
        }

        fn packet(&mut self, waveform: &[f32]) -> Vec<u8> {
            let mut packet = header(self.sequence, self.timestamp, self.ssrc);
            for sample in waveform {
                let left_aligned = (*sample * 8_388_608.0) as i32;
                packet.extend_from_slice(&left_aligned.to_be_bytes()[1..]);
            }
            self.sequence = self.sequence.wrapping_add(1);
            self.timestamp = self.timestamp.wrapping_add(waveform.len() as u32);
            self.now += Duration::from_millis(1);
            packet
        }

        fn feed(&mut self, receiver: &mut Receiver, waveform: &[f32]) {
            for samples in waveform.chunks(48) {
                let packet = self.packet(samples);
                receiver.receive(Packet::parse(&packet, PT).unwrap(), self.now);
            }
        }
    }

    fn waveform(from: i64, to: i64, drop_frame: bool) -> Vec<f32> {
        let rate = if drop_frame {
            TimecodeRate::Fps29_97
        } else {
            RATE
        };
        let frames: Vec<_> = (from..to)
            .map(|frame| TimecodePosition::from_frames(frame, rate, drop_frame))
            .collect();
        ltc::generate(&frames, SAMPLE_RATE as f32)
    }

    #[test]
    fn rtp_waveform_locks_before_arm_and_never_chases_across_a_gap() {
        let mut receiver = receiver();
        receiver.clock.configure_cues(
            vec![
                cue("before", 20),
                cue("first", 40),
                cue("gap", 60),
                cue("after", 105),
            ],
            None,
        );
        let mut stream = Stream::new();
        let audio = waveform(0, 125, false);
        let packets: Vec<_> = audio.chunks(48).collect();
        stream.feed(&mut receiver, &audio[..48 * 1100]);
        assert!(receiver.status.locked);
        assert!(receiver.clock.snapshot_at(stream.now).position.is_none());
        assert_eq!(
            receiver.status.lost_packets, 0,
            "sequence and timestamp both wrap normally"
        );
        receiver.arm(stream.now).unwrap();
        assert!(
            receiver.clock.pending_cues().is_empty(),
            "arm takes its baseline without a crossing"
        );

        for samples in &packets[1100..1800] {
            stream.feed(&mut receiver, samples);
        }
        let dropped = stream.packet(packets[1800]);
        stream.feed(&mut receiver, packets[1801]);
        assert_eq!(receiver.status.lost_packets, 1);
        assert!(!receiver.status.armed);
        assert!(receiver.clock.snapshot_at(stream.now).position.is_none());
        assert!(receiver.arm(stream.now).is_err());
        receiver.receive(Packet::parse(&dropped, PT).unwrap(), stream.now);
        assert_eq!(
            receiver.status.discarded_packets, 1,
            "late data cannot repair an already declared gap"
        );

        for samples in &packets[1802..3200] {
            stream.feed(&mut receiver, samples);
        }
        assert!(receiver.status.locked);
        assert!(
            !receiver.status.armed,
            "reacquisition requires an operator arm"
        );
        receiver.arm(stream.now).unwrap();
        for samples in &packets[3200..] {
            stream.feed(&mut receiver, samples);
        }
        let fired: Vec<_> = receiver
            .clock
            .pending_cues()
            .into_iter()
            .filter_map(|entry| match entry.event {
                CueEvent::Fired { id, .. } => Some(id),
                _ => None,
            })
            .collect();
        assert_eq!(fired, ["after"]);
        let previous = receiver.clock.as_run_lines().into_iter().find(|line| line.id == "first").unwrap();
        assert_eq!(previous.outcome, Some(crate::timecode::CueOutcome::Cancelled));
    }

    #[test]
    fn timeouts_silence_timestamp_and_ssrc_break_the_arm() {
        for case in [
            "RTP timeout",
            "silence",
            "no decoded frames",
            "timestamp",
            "SSRC",
            "seek",
        ] {
            let mut receiver = receiver();
            let mut stream = Stream::new();
            let audio = waveform(0, 36, false);
            stream.feed(&mut receiver, &audio[..48 * 1100]);
            receiver.arm(stream.now).unwrap();
            let epoch = receiver.clock.source_epoch();
            match case {
                "RTP timeout" => receiver.expire(stream.now + RTP_TIMEOUT),
                "silence" => stream.feed(&mut receiver, &[0.0; QUIET_SAMPLES]),
                "no decoded frames" => stream.feed(&mut receiver, &[0.8; 48 * 160]),
                "timestamp" => {
                    stream.timestamp = stream.timestamp.wrapping_add(1);
                    stream.feed(&mut receiver, &[0.8; 48]);
                }
                "SSRC" => {
                    stream.ssrc += 1;
                    stream.feed(&mut receiver, &[0.8; 48]);
                    assert_eq!(
                        receiver.rtp.as_ref().unwrap().ssrc,
                        17,
                        "foreign SSRC cannot claim the active stream"
                    );
                    stream.now += RTP_TIMEOUT;
                    stream.feed(&mut receiver, &[0.8; 48]);
                    assert_eq!(receiver.rtp.as_ref().unwrap().ssrc, 18);
                }
                "seek" => stream.feed(&mut receiver, &waveform(300, 305, false)),
                _ => unreachable!(),
            }
            assert!(!receiver.status.armed, "{case}");
            assert!(!receiver.status.locked, "{case}");
            assert!(receiver.status.reason.is_some(), "{case}");
            assert!(receiver.clock.source_epoch() > epoch, "{case}");
        }
    }

    #[test]
    fn strict_numbering_and_frame_rate_are_required_for_lock() {
        let mut receiver = receiver();
        let mut stream = Stream::new();
        stream.feed(&mut receiver, &waveform(0, 40, true));
        assert!(
            !receiver.status.locked,
            "30 non-drop must reject the raw drop-frame bit"
        );
        assert!(receiver.latest.is_none());
        let positions: Vec<_> = (0..50)
            .map(|p| TimecodePosition::from_frames(p, TimecodeRate::Fps25, false))
            .collect();
        stream.feed(
            &mut receiver,
            &ltc::generate(&positions, SAMPLE_RATE as f32),
        );
        assert!(!receiver.status.locked, "25 fps is not 30 fps");
    }

    #[test]
    fn an_opted_in_short_cut_recovers_without_crossing_the_hole() {
        let mut receiver = receiver();
        receiver.auto_recover = true;
        receiver.clock.configure_cues(
            vec![cue("played", 40), cue("inside-cut", 55), cue("after", 75)],
            None,
        );
        let audio = waveform(0, 100, false);
        let packets: Vec<_> = audio.chunks(48).collect();
        let mut stream = Stream::new();
        for samples in &packets[..1100] {
            stream.feed(&mut receiver, samples);
        }
        assert!(receiver.status.locked);
        assert!(
            !receiver.status.armed,
            "first lock still needs an explicit Arm"
        );
        receiver.arm(stream.now).unwrap();
        for samples in &packets[1100..1800] {
            stream.feed(&mut receiver, samples);
        }
        for samples in &packets[1800..1900] {
            stream.packet(samples);
        }
        receiver.expire(stream.now);
        assert!(receiver.status.recovering);
        assert!(!receiver.status.armed);
        assert!(receiver.clock.snapshot_at(stream.now).position.is_none());
        for samples in &packets[1900..2200] {
            stream.feed(&mut receiver, samples);
        }
        assert!(receiver.status.armed);
        assert!(!receiver.status.recovering);
        let recovery_ms = receiver.status.last_recovery_ms.unwrap();
        assert!(recovery_ms <= 270, "LTC recovery took {recovery_ms} ms");
        eprintln!("simulated 100 ms RTP cut: restored and armed after {recovery_ms} ms from the fault observation");
        for samples in &packets[2200..] {
            stream.feed(&mut receiver, samples);
        }
        let fired: Vec<_> = receiver
            .clock
            .pending_cues()
            .into_iter()
            .filter_map(|entry| match entry.event {
                CueEvent::Fired { id, .. } => Some(id),
                _ => None,
            })
            .collect();
        assert_eq!(fired, ["after"]);
        let previous = receiver.clock.as_run_lines().into_iter().find(|line| line.id == "played").unwrap();
        assert_eq!(previous.outcome, Some(crate::timecode::CueOutcome::Cancelled));
    }

    #[test]
    fn one_provisional_duplicate_after_a_cut_cannot_abort_recovery_or_hide_a_second_jump() {
        for second_jump in [false, true] {
            let origin = Instant::now();
            let mut receiver = receiver();
            receiver.recovery = Some(Recovery {
                before: FrameStamp { position: at(100), at: origin, ssrc: 17, timestamp: 0 },
                verified: None,
                started: origin,
                measured_fps: 30.0,
                ignored_initial_frame: false,
                ignored_initial_numbering: false,
                cue_revision: 0,
                macro_revision: 0,
                state_restore: Some(Arc::new(AtomicBool::new(false))),
            });
            receiver.status.recovering = true;
            receiver.rtp = Some(RtpContinuity {
                ssrc: 31, next_sequence: 0, next_timestamp: 0, last_packet: origin,
            });
            let then = origin + Duration::from_secs(12);
            assert!(receiver.observe_position(at(460), 480, then));
            assert!(receiver.observe_position(at(460), 2_080, then + Duration::from_millis(33)));
            assert!(receiver.recovery.is_some());
            let next = if second_jump { 460 } else { 461 };
            assert_eq!(receiver.observe_position(at(next), 3_680, then + Duration::from_millis(67)), !second_jump);
            assert_eq!(receiver.recovery.is_some(), !second_jump);
        }
    }

    #[test]
    fn a_long_network_cut_holds_crossings_until_state_recovery_is_confirmed() {
        for seconds in [12, 31, 90, 300] {
            long_cut_at(seconds);
        }
    }

    fn long_cut_at(seconds: u64) {
        let mut receiver = receiver();
        receiver.restore_on_off = true;
        let mut missed = cue("missed", 94);
        missed.repeat = Some(CueRepeat::Pass);
        let additional_frames = ((seconds - 12) * 30) as i64;
        let mut next = cue("next", 620 + additional_frames);
        next.repeat = Some(CueRepeat::Pass);
        receiver.clock.configure_cues(vec![cue("start-show", 40), missed, next], None);
        let clock = receiver.clock.clone();
        let mut stream = Stream::new();
        stream.feed(&mut receiver, &waveform(0, 38, false));
        receiver.arm(stream.now).unwrap();
        stream.feed(&mut receiver, &waveform(38, 63, false));
        let opening = clock.pending_cues().into_iter()
            .find(|entry| matches!(&entry.event, CueEvent::Fired { id, .. } if id == "start-show")).unwrap();
        assert_eq!(clock.confirm_cues(&[(opening.seq, crate::timecode::CueOutcome::Delivered)]), 1);

        // Physical trace: more than 12 s without RTP and about 2.5 s of RTP with zero PCM
        // after the sender restarted. A different RTP timestamp epoch may follow the same LTC.
        stream.now += Duration::from_secs(seconds);
        receiver.expire(stream.now);
        stream.ssrc = 999;
        stream.timestamp = 235;
        stream.feed(&mut receiver, &vec![0.0; 120_000]);
        stream.feed(&mut receiver, &waveform(498 + additional_frames, 534 + additional_frames, false));
        assert!(receiver.status.locked && receiver.status.restoring && !receiver.status.armed);
        let input = Aes67Input::default();
        *input.lifecycle.lock().unwrap() = Some(Arc::new(ListeningSession {
            receiver: Mutex::new(receiver), retry_wake: Condvar::new(),
        }));
        let ticket = input.recovery_ticket().unwrap();
        let targets = clock.aes67_recovery_cues(
            ticket.generation, ticket.revisions.0, ticket.before, 0, ticket.advance, Some(ticket.failure_anchor),
        )
            .unwrap().unwrap();
        assert_eq!(targets.iter().map(|row| row.cue.id.as_str()).collect::<Vec<_>>(), ["missed"]);
        assert!(clock.pending_cues().is_empty());
        assert!(input.finish_state_recovery(&ticket, Ok(())).unwrap());
        assert!(!input.finish_state_recovery(&ticket, Ok(())).unwrap());
        let lifecycle = input.lifecycle.lock().unwrap();
        let mut receiver = lifecycle.as_ref().unwrap().receiver.lock().unwrap();
        stream.feed(&mut receiver, &waveform(534 + additional_frames, 625 + additional_frames, false));
        let ids = clock.as_run_lines().into_iter().map(|line| line.id).collect::<Vec<_>>();
        assert_eq!(ids, ["start-show", "next"]);
    }

    #[test]
    fn state_recovery_resolves_more_than_one_rtp_epoch_without_accepting_bad_phase() {
        let start = FrameStamp { position: at(1), at: Instant::now(), ssrc: 2, timestamp: u32::MAX - 15 };
        let seconds = 94_000_u64;
        let advance = (seconds * 30) as i64;
        let samples = seconds * SAMPLE_RATE as u64;
        let mut resumed = FrameStamp {
            position: at(start.position.to_frames() + advance),
            at: start.at + Duration::from_secs(seconds),
            ssrc: start.ssrc,
            timestamp: start.timestamp.wrapping_add(samples as u32),
        };
        assert_eq!(resumed.state_recovery_advance(start, 30.0), Some(advance));
        resumed.timestamp = resumed.timestamp.wrapping_add(1_600);
        assert_eq!(resumed.state_recovery_advance(start, 30.0), None);
        resumed.ssrc += 1;
        assert_eq!(resumed.state_recovery_advance(start, 30.0), Some(advance));
        resumed.position = at(resumed.position.to_frames() + 3);
        assert_eq!(resumed.state_recovery_advance(start, 30.0), None);
    }

    #[test]
    fn control_carrier_loss_at_the_due_frame_keeps_ltc_and_omits_the_cue() {
        for frames_without_control in [16, 1_100] {
            recover_control_carrier_after(frames_without_control);
        }
    }

    fn recover_control_carrier_after(frames_without_control: i64) {
        let control_returns_at = 94 + frames_without_control;
        let mut receiver = receiver();
        receiver.restore_on_off = true;
        // The OSC watchdog has not yet noticed the cut.
        receiver.console_session = Some(1);
        let carrier = Arc::new(AtomicBool::new(true));
        let observed_carrier = carrier.clone();
        receiver.control_carrier = Some(Arc::new(move || observed_carrier.load(Ordering::SeqCst)));
        let mut missed = cue("missed", 94);
        missed.repeat = Some(CueRepeat::Pass);
        let mut next = cue("next", control_returns_at + 15);
        next.repeat = Some(CueRepeat::Pass);
        receiver.clock.configure_cues(vec![cue("start-show", 40), missed, next], None);
        let clock = receiver.clock.clone();
        let mut stream = Stream::new();
        stream.feed(&mut receiver, &waveform(0, 38, false));
        receiver.arm(stream.now).unwrap();
        stream.feed(&mut receiver, &waveform(38, 94, false));
        let start = clock.pending_cues().into_iter()
            .find(|row| matches!(&row.event, CueEvent::Fired { id, .. } if id == "start-show")).unwrap();
        assert_eq!(clock.confirm_cues(&[(start.seq, crate::timecode::CueOutcome::Delivered)]), 1);
        carrier.store(false, Ordering::SeqCst);
        stream.feed(&mut receiver, &waveform(94, control_returns_at, false));
        assert!(receiver.status.locked && receiver.status.restoring && !receiver.status.armed);
        assert!(receiver.arm(stream.now).is_err());
        assert_eq!(receiver.console_session, Some(1));
        assert!(clock.pending_cues().is_empty());

        let input = Aes67Input::default();
        let listener = Arc::new(ListeningSession {
            receiver: Mutex::new(receiver), retry_wake: Condvar::new(),
        });
        *input.lifecycle.lock().unwrap() = Some(listener.clone());
        let ticket = input.recovery_ticket().unwrap();
        assert!(ticket.advance >= frames_without_control - 1);
        let targets = clock.aes67_recovery_cues(
            ticket.generation, ticket.revisions.0, ticket.before, 0, ticket.advance, Some(ticket.failure_anchor),
        )
            .unwrap().unwrap();
        assert_eq!(targets.iter().map(|row| row.cue.id.as_str()).collect::<Vec<_>>(), ["missed"]);
        assert!(!input.finish_state_recovery(&ticket, Ok(())).unwrap());
        let feed = |stream: &mut Stream, from, to| {
            stream.feed(&mut listener.receiver.lock().unwrap(), &waveform(from, to, false));
        };
        carrier.store(true, Ordering::SeqCst);
        feed(&mut stream, control_returns_at, control_returns_at + 2);
        // A second flap while the first restoration is still in flight
        // revokes that transaction before the later link can publish Arm.
        carrier.store(false, Ordering::SeqCst);
        feed(&mut stream, control_returns_at + 2, control_returns_at + 4);
        assert!(ticket.cancel.load(Ordering::SeqCst));
        carrier.store(true, Ordering::SeqCst);
        feed(&mut stream, control_returns_at + 4, control_returns_at + 6);
        assert!(!input.finish_state_recovery(&ticket, Ok(())).unwrap());
        let current = input.recovery_ticket().unwrap();
        assert!(input.finish_state_recovery(&current, Ok(())).unwrap());
        assert!(!input.finish_state_recovery(&current, Ok(())).unwrap());
        feed(&mut stream, control_returns_at + 6, control_returns_at + 22);
        let ids = clock.as_run_lines().into_iter().map(|line| line.id).collect::<Vec<_>>();
        assert_eq!(ids, ["start-show", "next"]);
    }

    #[test]
    fn an_explicit_disarm_withdraws_automatic_intent_after_the_control_link_returns() {
        let mut receiver = receiver();
        receiver.restore_on_off = true;
        let mut stream = Stream::new();
        stream.feed(&mut receiver, &waveform(0, 38, false));
        receiver.arm(stream.now).unwrap();
        receiver.console_session = Some(1);
        let generation = receiver.generation;
        let input = Aes67Input::default();
        let listener = Arc::new(ListeningSession { receiver: Mutex::new(receiver), retry_wake: Condvar::new() });
        *input.lifecycle.lock().unwrap() = Some(listener.clone());

        assert!(input.observe_console(generation, None));
        let cancel = listener.receiver.lock().unwrap().recovery.as_ref().unwrap()
            .state_restore.as_ref().unwrap().clone();
        input.set_armed(false, None).unwrap();
        assert!(input.observe_console(generation, Some(2)));
        stream.feed(&mut listener.receiver.lock().unwrap(), &waveform(38, 70, false));

        assert!(cancel.load(Ordering::SeqCst));
        assert!(input.recovery_ticket().is_none());
        assert!(input.status().locked && !input.status().armed);
    }

    #[test]
    fn a_changed_cue_configuration_can_cancel_without_waiting_for_more_ltc() {
        for library in [false, true] {
            let mut receiver = receiver();
            receiver.restore_on_off = true;
            let mut stream = Stream::new();
            stream.feed(&mut receiver, &waveform(0, 38, false));
            receiver.arm(stream.now).unwrap();
            receiver.console_session = Some(1);
            let generation = receiver.generation;
            let clock = receiver.clock.clone();
            let input = Aes67Input::default();
            *input.lifecycle.lock().unwrap() = Some(Arc::new(ListeningSession {
                receiver: Mutex::new(receiver), retry_wake: Condvar::new(),
            }));
            assert!(input.observe_console(generation, None));
            assert!(input.status().recovering);

            if library {
                clock.invalidate_recovery_macro_library();
            } else {
                clock.set_offset_frames(1);
            }
            assert!(input.observe_console(generation, None));
            assert!(!input.status().recovering && !input.status().armed);
        }
    }

    #[test]
    fn a_reopened_socket_locks_without_arming_or_crossing_the_gap() {
        let mut receiver = receiver();
        receiver.auto_recover = true;
        receiver.clock.configure_cues(
            vec![cue("played", 40), cue("inside-cut", 55), cue("after", 90)],
            None,
        );
        let audio = waveform(0, 100, false);
        let mut stream = Stream::new();
        stream.feed(&mut receiver, &audio[..48 * 1100]);
        let old_epoch = receiver.status.socket_epoch;
        receiver.arm_at_socket(Some(old_epoch), stream.now).unwrap();
        stream.feed(&mut receiver, &audio[48 * 1100..48 * 1800]);
        for packet in audio[48 * 1800..48 * 1900].chunks(48) {
            stream.packet(packet);
        }
        receiver.expire(stream.now);
        assert!(receiver.status.recovering);

        assert!(receiver.socket_failed(io::ErrorKind::NetworkDown.into(), stream.now));
        assert!(receiver.status.reconnecting);
        assert!(!receiver.status.open);
        assert!(receiver.recovery.is_none());
        let session = ListeningSession {
            receiver: Mutex::new(receiver),
            retry_wake: Condvar::new(),
        };
        let mut attempts = 0;
        let mut delay = SOCKET_RETRY_DELAY;
        assert_eq!(
            reopen_socket(&session, &mut delay, || {
                attempts += 1;
                if attempts == 1 {
                    Err(OpenSocketError {
                        message: "The test interface has no IPv4 address.".into(),
                        retryable: true,
                    })
                } else {
                    Ok(())
                }
            }),
            Some(())
        );
        assert_eq!(attempts, 2);
        assert_eq!(delay, Duration::from_secs(1), "opening alone must not reset retry pacing");

        let mut receiver = session.receiver.lock().unwrap();
        assert!(receiver.status.open);
        assert!(!receiver.status.reconnecting);
        stream.feed(&mut receiver, &audio[48 * 1900..48 * 2800]);
        assert!(receiver.status.locked);
        assert!(!receiver.status.armed);
        assert!(receiver.clock.snapshot_at(stream.now).position.is_none());
        assert!(receiver.arm_at_socket(Some(old_epoch), stream.now).is_err());
        let new_epoch = receiver.status.socket_epoch;
        receiver.arm_at_socket(Some(new_epoch), stream.now).unwrap();
        stream.feed(&mut receiver, &audio[48 * 2800..]);

        let fired: Vec<_> = receiver
            .clock
            .pending_cues()
            .into_iter()
            .filter_map(|order| match order.event {
                CueEvent::Fired { id, .. } => Some(id),
                _ => None,
            })
            .collect();
        assert_eq!(fired, ["after"]);
        let previous = receiver.clock.as_run_lines().into_iter()
            .find(|line| line.id == "played").unwrap();
        assert_eq!(previous.outcome, Some(crate::timecode::CueOutcome::Cancelled));
    }

    #[test]
    fn arm_intent_expires_after_disarm_or_loss_on_the_same_socket() {
        let mut receiver = receiver();
        let audio = waveform(0, 100, false);
        let mut stream = Stream::new();
        stream.feed(&mut receiver, &audio[..48 * 1100]);
        let first = receiver.status.socket_epoch;
        receiver.arm_at_socket(Some(first), stream.now).unwrap();
        receiver.disarm();
        assert!(receiver.status.locked);
        assert!(receiver.arm_at_socket(Some(first), stream.now).is_err());
        let before_loss = receiver.status.socket_epoch;

        for packet in audio[48 * 1100..48 * 1300].chunks(48) {
            stream.packet(packet);
        }
        receiver.expire(stream.now);
        assert!(!receiver.status.locked);
        stream.feed(&mut receiver, &audio[48 * 1300..48 * 1600]);
        assert!(receiver.status.locked, "a warm input should relock within 300 ms of returning PCM");
        assert!(!receiver.status.armed);
        assert!(receiver.arm_at_socket(Some(before_loss), stream.now).is_err());
        let current = receiver.status.socket_epoch;
        receiver.arm_at_socket(Some(current), stream.now).unwrap();
    }

    #[test]
    fn stop_during_reopen_discards_the_candidate_and_releases_the_lease_once() {
        let input = Aes67Input::default();
        let mut receiver = receiver();
        let clock = Arc::clone(&receiver.clock);
        assert!(receiver.socket_failed(io::ErrorKind::NetworkDown.into(), Instant::now()));
        let session = Arc::new(ListeningSession {
            receiver: Mutex::new(receiver),
            retry_wake: Condvar::new(),
        });
        *input.lifecycle.lock().unwrap() = Some(Arc::clone(&session));
        let opened_socket = Arc::new(());
        let mut delay = SOCKET_RETRY_DELAY;
        assert!(reopen_socket(&session, &mut delay, || {
            input.stop();
            clock.activate_aes67_ltc(GENERATION + 1).unwrap();
            Ok(Arc::clone(&opened_socket))
        }).is_none());
        assert_eq!(Arc::strong_count(&opened_socket), 1);
        assert!(!input.status().open);
        assert!(!session.receiver.lock().unwrap().status.reconnecting);
        assert!(
            reopen_socket::<()>(&session, &mut delay, || panic!("Stop must prevent any more attempts"))
                .is_none()
        );
        assert!(clock.activate_aes67_ltc(GENERATION + 2).is_err());
    }

    #[test]
    fn a_permission_error_on_receive_leaves_the_listener_stopped() {
        let mut receiver = receiver();
        assert!(!receiver.socket_failed(io::ErrorKind::PermissionDenied.into(), Instant::now()));
        assert!(!receiver.status.open);
        assert!(!receiver.status.reconnecting);
        assert!(receiver.status.reason.unwrap().contains("Stop the input"));
    }

    #[test]
    fn recovery_intent_does_not_survive_cancellation_or_a_new_timeline() {
        let audio = waveform(0, 75, false);
        let packets: Vec<_> = audio.chunks(48).collect();
        for interruption in ["cancel", "sender", "seek", "timestamp", "long cut"] {
            let mut receiver = receiver();
            receiver.auto_recover = true;
            let mut stream = Stream::new();
            for samples in &packets[..1100] {
                stream.feed(&mut receiver, samples);
            }
            receiver.arm(stream.now).unwrap();
            for samples in &packets[1100..1180] {
                stream.packet(samples);
            }
            receiver.expire(stream.now);
            assert!(receiver.status.recovering, "{interruption}");
            match interruption {
                "cancel" => receiver.disarm(),
                "sender" => stream.ssrc += 1,
                "seek" => {
                    stream.feed(&mut receiver, &waveform(400, 440, false));
                    assert!(receiver.status.locked);
                    assert!(!receiver.status.armed);
                    assert!(!receiver.status.recovering);
                    continue;
                }
                "timestamp" => stream.timestamp = stream.timestamp.wrapping_add(4800),
                "long cut" => stream.now += RECOVERY_WINDOW,
                _ => unreachable!(),
            }
            for samples in &packets[1180..] {
                stream.feed(&mut receiver, samples);
            }
            assert!(
                receiver.status.locked,
                "{interruption}: manual Arm remains available after lock"
            );
            assert!(!receiver.status.armed, "{interruption}");
            assert!(!receiver.status.recovering, "{interruption}");
            assert!(receiver.status.last_recovery_ms.is_none(), "{interruption}");
        }
    }

    #[test]
    fn a_tentative_early_label_cannot_anchor_or_hide_a_persistent_seek() {
        for seek in [false, true] {
            let mut receiver = receiver();
            let now = Instant::now();
            receiver.recovery = Some(Recovery {
                before: FrameStamp {
                    position: at(100),
                    at: now,
                    ssrc: 17,
                    timestamp: 0,
                },
                verified: None,
                started: now,
                measured_fps: 30.0,
                ignored_initial_frame: false,
                ignored_initial_numbering: false,
                cue_revision: 0,
                macro_revision: 0,
                state_restore: None,

            });
            receiver.status.recovering = true;
            receiver.status.measured_fps = Some(30.0);
            receiver.rtp = Some(RtpContinuity {
                ssrc: 17,
                next_sequence: 0,
                next_timestamp: 4800,
                last_packet: now,
            });
            receiver.observe_position(at(104), 4800, now + Duration::from_millis(100));
            assert!(
                receiver.latest.is_none(),
                "the tentative label never sets the baseline"
            );
            assert!(receiver.status.recovering);
            for frame in 104..107 {
                let at_time = now + Duration::from_millis((frame - 100) as u64 * 33);
                let timestamp = (frame - 100) as u32 * 1600;
                receiver.observe_position(at(frame + i64::from(seek)), timestamp, at_time);
            }
            assert_eq!(receiver.status.armed, !seek);
            assert!(receiver.clock.pending_cues().is_empty());
        }
    }

    #[test]
    fn changes_during_a_gap_require_manual_arm_without_losing_signal_lock() {
        use crate::timecode::CueDrive;

        let audio = waveform(0, 100, false);
        let packets: Vec<_> = audio.chunks(48).collect();
        for change in ["no change", "list", "macro library", "offset", "drive", "monitor", "reset", "go"] {
            let mut receiver = receiver();
            receiver.auto_recover = true;
            receiver.clock.configure_cues(vec![cue("after", 75)], None);
            let mut stream = Stream::new();
            for samples in &packets[..1100] {
                stream.feed(&mut receiver, samples);
            }
            receiver.arm(stream.now).unwrap();
            for samples in &packets[1100..1800] {
                stream.feed(&mut receiver, samples);
            }
            for samples in &packets[1800..1900] {
                stream.packet(samples);
            }
            receiver.expire(stream.now);
            assert!(receiver.status.recovering);
            let clock = Arc::clone(&receiver.clock);
            match change {
                "no change" => {
                    clock.set_offset_frames(0);
                    clock.set_drive(CueDrive::Timecode);
                    clock.set_rehearsing(false);
                    clock.clear_rehearsal_plan();
                }
                "list" => {
                    clock.configure_cues_with_settings(vec![cue("after", 75)], None, 0, CueDrive::Timecode);
                }
                "macro library" => clock.invalidate_recovery_macro_library(),
                "offset" => { clock.set_offset_frames(3); clock.set_offset_frames(0); }
                "drive" => { clock.set_drive(CueDrive::Sequential); clock.set_drive(CueDrive::Timecode); }
                "monitor" => { clock.set_rehearsing(true); clock.set_rehearsing(false); }
                "reset" => clock.reset_cues(),
                "go" => { clock.sequential_go(); }
                _ => unreachable!(),
            }
            let prior = clock.pending_cues().len();
            for samples in &packets[1900..2230] {
                stream.feed(&mut receiver, samples);
            }
            assert!(receiver.status.locked && !receiver.status.recovering, "{change}");
            assert_eq!(receiver.status.armed, change == "no change", "{change}");
            assert_eq!(clock.pending_cues().len(), prior);
            if change != "no change" {
                assert!(clock.snapshot_at(stream.now).position.is_none(), "{change}");
                assert!(
                    receiver.status.reason.as_deref().is_some_and(|reason| {
                        reason.contains("cue settings or macro library changed")
                    }),
                    "{change}: {:?}",
                    receiver.status.reason
                );
                receiver.arm(stream.now).unwrap();
                assert!(receiver.status.reason.is_none(), "{change}");
                assert_eq!(clock.pending_cues().len(), prior);
            }
            if change != "go" {
                for samples in &packets[2230..] {
                    stream.feed(&mut receiver, samples);
                }
                let receipts = clock.pending_cues();
                assert_eq!(receipts.len(), prior + 1, "{change}");
                assert!(matches!(&receipts[prior].event, CueEvent::Fired { id, .. } if id == "after"));
            }
        }
    }

    #[test]
    fn sync_timestamps_survive_packet_boundaries_polarity_and_rtp_wrap() {
        for drop_frame in [false, true] {
            let rate = if drop_frame { TimecodeRate::Fps29_97 } else { RATE };
            let audio = waveform(-8, 24, drop_frame);
            let mut reference = Vec::new();
            for (sizes, polarity) in [(&[48][..], 1.0), (&[480][..], -1.0), (&[1, 479, 48, 480, 169, 37][..], 1.0)] {
                let mut receiver = Receiver::new(Arc::new(TimecodeState::default()), GENERATION, rate, false);
                let mut stream = Stream::new();
                stream.timestamp = u32::MAX - 14_399;
                let start = stream.now;
                let mut stamps = Vec::new();
                let mut offset = 0;
                for size in sizes.iter().copied().cycle() {
                    let end = (offset + size).min(audio.len());
                    let samples: Vec<_> = audio[offset..end].iter().map(|sample| sample * polarity).collect();
                    let packet = stream.packet(&samples);
                    let arrival = start + Duration::from_secs_f64(end as f64 / SAMPLE_RATE as f64);
                    receiver.receive(Packet::parse(&packet, PT).unwrap(), arrival);
                    if let Some(frame) = receiver.latest {
                        let stamp = (frame.position, frame.timestamp);
                        if stamps.last() != Some(&stamp) { stamps.push(stamp); }
                    }
                    offset = end;
                    if end == audio.len() { break; }
                }
                assert!(receiver.status.locked);
                assert!(stamps.windows(2).any(|pair| pair[0].1 > pair[1].1), "RTP wrapped");
                assert!(stamps.iter().any(|(position, _)| position.to_frames() == 0), "LTC crossed midnight");
                assert!(stamps.windows(2).all(|pair| pair[1].1.wrapping_sub(pair[0].1) == 1600));
                if reference.is_empty() { reference = stamps; }
                else { assert_eq!(stamps, reference); }
            }
        }
    }
}
