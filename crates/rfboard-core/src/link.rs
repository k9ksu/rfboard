//! A stand-in for a Data2G ARQ session, for trying RFBOARD on one computer.
//!
//! In plain terms: instead of a radio, the BBS and user programs pass their bytes
//! through this model, which holds each burst back as long as Data2G would take to
//! send it. So a sync that would take 40 seconds on the air takes 40 seconds here (or
//! less, with the speed-up switch), and the airtime numbers on screen are what the
//! air would cost.
//!
//! The model (approximate, from KC2G's docs and RFCHAT's on-air tests, not measured
//! on ARQ): a burst is a 1.0 s preamble, a 1.44 s control block and up to 8 data blocks
//! of 1.44 s. Block size depends on bandwidth and conditions. Turns alternate; a side
//! with nothing to say answers with a control-only burst (2.3 s). Connecting and
//! disconnecting each take two control-only bursts. Every burst arrives (ARQ resends
//! are folded into the poorer conditions' smaller blocks).

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Cond {
    Good,
    Fair,
    Poor,
}

pub const PREAMBLE_S: f64 = 1.0;
pub const BLOCK_S: f64 = 1.44;
pub const CONTROL_ONLY_S: f64 = 2.3;
pub const TURN_S: f64 = 0.5;
pub const MAX_BLOCKS: usize = 8;

/// Bytes per data block. 500 Hz: Data2G's n10 modes (16QAM 3/4, QPSK 1/2, QPSK 1/5).
/// 2400 Hz: w48 modes, from their payload rates x 1.44 s (approximate).
pub fn block_bytes(wide: bool, c: Cond) -> usize {
    match (wide, c) {
        (false, Cond::Good) => 184,
        (false, Cond::Fair) => 60,
        (false, Cond::Poor) => 23,
        (true, Cond::Good) => 1260,
        (true, Cond::Fair) => 840,
        (true, Cond::Poor) => 275,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    User,
    Bbs,
}

impl Side {
    pub fn other(self) -> Side {
        match self {
            Side::User => Side::Bbs,
            Side::Bbs => Side::User,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Connecting,
    Up,
    Closing,
    Down,
}

/// A burst on the air: who sends, how many bytes, when it ends.
#[derive(Clone, Debug)]
struct Burst {
    from: Side,
    data: Vec<u8>,
    ends: f64,
}

/// Bytes delivered by a finished burst.
#[derive(Clone, Debug)]
pub struct Delivered {
    pub to: Side,
    pub data: Vec<u8>,
    pub air_s: f64,
}

pub struct Channel {
    pub wide: bool,
    pub cond: Cond,
    pub phase: Phase,
    /// Simulated seconds since the call began.
    pub t: f64,
    free_at: f64,
    pending: [Vec<u8>; 2],
    on_air: Option<Burst>,
    /// Whose turn it is next.
    turn: Side,
    pub air_s: [f64; 2],
    pub bytes: [usize; 2],
    pub keyed: Option<Side>,
}

fn ix(s: Side) -> usize {
    match s {
        Side::User => 0,
        Side::Bbs => 1,
    }
}

impl Channel {
    /// The user's station calls: CONNECT and CONNECT_ACK.
    pub fn connect(wide: bool, cond: Cond) -> Self {
        let free_at = 2.0 * (CONTROL_ONLY_S + TURN_S);
        Self {
            wide,
            cond,
            phase: Phase::Connecting,
            t: 0.0,
            free_at,
            pending: [vec![], vec![]],
            on_air: None,
            turn: Side::User,
            air_s: [CONTROL_ONLY_S, CONTROL_ONLY_S],
            bytes: [0, 0],
            keyed: Some(Side::User),
        }
    }

    pub fn send(&mut self, from: Side, data: &[u8]) {
        self.pending[ix(from)].extend_from_slice(data);
    }

    pub fn idle(&self) -> bool {
        self.on_air.is_none() && self.pending.iter().all(|p| p.is_empty()) && self.t >= self.free_at
    }

    pub fn queued(&self, s: Side) -> usize {
        self.pending[ix(s)].len()
    }

    /// DISC and DISC_ACK, once what's queued has gone.
    pub fn close(&mut self) {
        if matches!(self.phase, Phase::Up | Phase::Connecting) {
            self.phase = Phase::Closing;
        }
    }

    /// Drops the link at once (an error, or the app closing).
    pub fn abort(&mut self) {
        self.phase = Phase::Down;
        self.on_air = None;
        self.keyed = None;
    }

    /// Seconds a burst of `n` bytes takes.
    pub fn burst_s(&self, n: usize) -> f64 {
        if n == 0 {
            return CONTROL_ONLY_S;
        }
        let bb = block_bytes(self.wide, self.cond);
        PREAMBLE_S + BLOCK_S + BLOCK_S * n.div_ceil(bb) as f64
    }

    /// Advances simulated time by `dt` seconds. Returns bytes that arrived.
    pub fn advance(&mut self, dt: f64) -> Vec<Delivered> {
        let mut out = vec![];
        let end = self.t + dt;
        while self.t < end && self.phase != Phase::Down {
            if let Some(b) = &self.on_air {
                if b.ends <= end {
                    let b = self.on_air.take().unwrap();
                    self.t = b.ends;
                    self.keyed = None;
                    let receiver = b.from.other();
                    let air = b.ends - self.free_at_start(&b);
                    out.push(Delivered { to: receiver, data: b.data, air_s: air });
                    // The receiver answers: with data if it has some (its next turn),
                    // else a control-only acknowledgement.
                    self.turn = receiver;
                    if self.pending[ix(receiver)].is_empty() {
                        self.air_s[ix(receiver)] += CONTROL_ONLY_S;
                        self.free_at = self.t + TURN_S + CONTROL_ONLY_S + TURN_S;
                        self.turn = b.from;
                    } else {
                        self.free_at = self.t + TURN_S;
                    }
                    continue;
                }
                self.t = end;
                break;
            }
            if self.t < self.free_at {
                if self.free_at > end {
                    self.t = end;
                    break;
                }
                self.t = self.free_at;
                if self.phase == Phase::Connecting {
                    self.phase = Phase::Up;
                }
                continue;
            }
            match self.phase {
                Phase::Up => {
                    let first = self.turn;
                    let who = [first, first.other()].into_iter().find(|s| !self.pending[ix(*s)].is_empty());
                    let Some(who) = who else {
                        self.t = end;
                        break;
                    };
                    let bb = block_bytes(self.wide, self.cond);
                    let n = self.pending[ix(who)].len().min(bb * MAX_BLOCKS);
                    let data: Vec<u8> = self.pending[ix(who)].drain(..n).collect();
                    let dur = self.burst_s(n);
                    self.air_s[ix(who)] += dur;
                    self.bytes[ix(who)] += n;
                    self.keyed = Some(who);
                    self.on_air = Some(Burst { from: who, data, ends: self.t + dur });
                    self.free_at = self.t;
                }
                Phase::Closing => {
                    if self.pending.iter().any(|p| !p.is_empty()) {
                        self.phase = Phase::Up;
                        continue;
                    }
                    self.air_s[0] += CONTROL_ONLY_S;
                    self.air_s[1] += CONTROL_ONLY_S;
                    self.t += 2.0 * (CONTROL_ONLY_S + TURN_S);
                    self.phase = Phase::Down;
                }
                _ => break,
            }
        }
        out
    }

    fn free_at_start(&self, b: &Burst) -> f64 {
        b.ends - self.burst_s(b.data.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_arrive_after_burst_time() {
        let mut c = Channel::connect(false, Cond::Fair);
        c.send(Side::User, &[1; 10]);
        assert!(c.advance(5.0).is_empty(), "still connecting");
        let d = c.advance(5.0); // connect 5.6 s, then a 3.88 s burst
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].to, Side::Bbs);
        assert_eq!(d[0].data.len(), 10);
        // 1 data block at Fair: 1.0 + 1.44 + 1.44
        assert!((c.burst_s(10) - 3.88).abs() < 1e-9);
    }

    #[test]
    fn big_transfer_takes_several_bursts() {
        let mut c = Channel::connect(false, Cond::Fair);
        c.send(Side::Bbs, &vec![7; 2000]);
        let mut got = 0;
        let mut t = 0.0;
        while got < 2000 && t < 600.0 {
            for d in c.advance(0.1) {
                got += d.data.len();
            }
            t += 0.1;
        }
        assert_eq!(got, 2000);
        // 2000 B at 60 B a block, 8 blocks a burst: 5 bursts, about 75 s with acks.
        assert!(t > 50.0 && t < 110.0, "{t}");
    }
}
