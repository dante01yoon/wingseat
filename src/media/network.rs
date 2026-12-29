//! How much of the network the picture may use.

use std::collections::VecDeque;
use std::time::Duration;

/// What the picture gets on a good network, in bits per second.
const MOST: f64 = 12e6;
/// Less would not make the picture follow any better, only harder to read.
const LEAST: f64 = 500e3;
/// Of what the network carries. The rest is for what the encoder overshoots, for repairs and for the
/// WebSocket.
const SHARE: f64 = 0.8;

/// How often to call [`Network::measured`].
pub const INTERVAL: Duration = Duration::from_millis(50);
/// Half a second. Wi-Fi often holds packets back for 0.1 s and then delivers them all.
const RECENT: usize = 10;
/// Packets that wait this much longer than they need to, all the time, wait in a queue.
const QUEUE: Duration = Duration::from_millis(50);
const HEAVY_LOSS: f32 = 0.1;
/// So long a queue will overflow, or has. The loss is no help then: it is counted over the last second, and
/// the news of it takes longer.
const DEEP_QUEUE: Duration = Duration::from_millis(300);
/// 0.2 s. A single late packet is only Wi-Fi.
const DEEP_FOR: usize = 4;
/// If it takes longer to empty, the picture goes on without waiting for it.
const LONGEST_PAUSE: Duration = Duration::from_secs(1);
/// Three seconds. str0m's first probes overflow a slow network too, and it comes down by itself.
const START: usize = 60;
/// A little over the second that the loss is counted over, so that no loss counts twice.
const RESTART: usize = 22;
/// What to measure from again after an overflow. str0m's own estimate needs a second to come down, and the
/// queue would overflow again. With much less, the keyframe alone would take too long.
const RESTART_ESTIMATE: f64 = 1e6;
/// Five seconds. After a queue, a large picture sent all at once would only fill it again.
const WARY: usize = 100;

/// str0m's estimate falls at every hiccup of a Wi-Fi network, and below what the picture needs if that is
/// little. So a lower one counts only if packets do wait in a queue or get lost, and for a while after.
pub struct Network {
    estimate: f64,
    /// The estimate that counts.
    carries: f64,
    /// The latest round trips.
    trips: VecDeque<Duration>,
    /// The quickest round trip, which grows slowly in case the route has changed.
    quickest: Duration,
    /// For how many more measurements a lower estimate counts.
    wary: usize,
    /// For how many more measurements an overflow does not count.
    starting: usize,
    /// For how many more measurements the picture is only just coming back.
    restarting: usize,
    /// The queue that the last pause was for, until it is gone.
    paused_for: Duration,
}

impl Network {
    pub fn new(estimate: f64) -> Self {
        let trips = VecDeque::with_capacity(RECENT);
        Self {
            estimate,
            carries: estimate,
            trips,
            quickest: Duration::MAX,
            wary: 0,
            starting: START,
            restarting: 0,
            paused_for: Duration::ZERO,
        }
    }

    pub fn estimated(&mut self, estimate: f64) {
        self.estimate = estimate;
        self.update();
    }

    /// The latest round trip, and which part of the packets of the last second was lost.
    ///
    /// Once a queue overflows, the browser can show nothing until the next keyframe, and Chrome asks for one
    /// only after three seconds. Then this returns how long to send nothing, for the queue to empty. After
    /// that, call [`restart`](Self::restart) and send a keyframe.
    #[must_use]
    pub fn measured(&mut self, trip: Duration, loss: f32) -> Option<Duration> {
        self.quickest = self.quickest.saturating_add(self.quickest / 1000).min(trip);
        if self.trips.len() == RECENT {
            self.trips.pop_front();
        }
        self.trips.push_back(trip);
        let is_waiting = self.trips.len() == RECENT && self.trips.iter().all(|&t| t > self.quickest + QUEUE);
        self.wary = if is_waiting || loss > HEAVY_LOSS { WARY } else { self.wary.saturating_sub(1) };
        self.update();

        self.starting = self.starting.saturating_sub(1);
        self.restarting = self.restarting.saturating_sub(1);
        let queue = trip - self.quickest;
        if queue < QUEUE {
            self.paused_for = Duration::ZERO;
        }
        // One that is as long after a pause as before was no queue. The route has changed.
        let deep = self.quickest + self.paused_for + DEEP_QUEUE;
        let is_deep =
            self.trips.len() >= DEEP_FOR && self.trips.iter().rev().take(DEEP_FOR).all(|&t| t > deep);
        let has_overflowed = is_deep || (loss > HEAVY_LOSS && queue > QUEUE);
        (has_overflowed && self.starting == 0 && self.restarting == 0).then(|| {
            (self.restarting, self.wary, self.paused_for) = (RESTART, WARY, queue);
            queue.min(LONGEST_PAUSE)
        })
    }

    /// Returns the estimate to measure from again.
    pub fn restart(&mut self) -> f64 {
        self.estimated(RESTART_ESTIMATE);
        RESTART_ESTIMATE
    }

    /// Whether the picture has to come back quickly rather than sharp.
    pub fn is_restarting(&self) -> bool {
        self.restarting > 0
    }

    fn update(&mut self) {
        if self.wary > 0 || self.estimate > self.carries {
            self.carries = self.estimate;
        }
    }

    /// For the encoder, in bits per second.
    pub fn bitrate(&self) -> i64 {
        (self.carries * SHARE).clamp(LEAST, MOST) as i64
    }

    /// str0m spreads packets out to match its own estimate. If that does not count, it would only hold
    /// them back. During a restart it can be far too low for a moment, but a keyframe sent all at once would
    /// overflow the queue again.
    pub fn is_estimate_believed(&self) -> bool {
        self.is_restarting() || self.estimate >= self.carries.max(LEAST)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(network: &mut Network, trips: &[u64]) -> i64 {
        trips.iter().for_each(|&ms| _ = network.measured(Duration::from_millis(ms), 0.0));
        network.bitrate()
    }

    #[test]
    fn the_picture_leaves_room_on_a_slow_network_and_takes_no_more_than_it_needs_on_a_fast_one() {
        for (estimate, bitrate) in [(3e6, 2_400_000), (15e6, 12_000_000), (1e8, 12_000_000), (4e4, 500_000)] {
            assert_eq!(Network::new(estimate).bitrate(), bitrate);
        }
    }

    #[test]
    fn a_lower_estimate_counts_only_while_packets_wait_in_a_queue() {
        let mut network = Network::new(15e6);
        after(&mut network, &[10; 10]);
        network.estimated(2e6);
        assert_eq!(network.bitrate(), 12_000_000);
        assert!(!network.is_estimate_believed());
        // Wi-Fi: nothing for a moment, and then as quick as before.
        assert_eq!(after(&mut network, &[90, 120, 100, 70, 30, 10, 80, 110, 90, 60, 20]), 12_000_000);
        assert_eq!(after(&mut network, &[100; 10]), 1_600_000, "every packet waits");
        assert!(network.is_estimate_believed());
        after(&mut network, &[10]);
        network.estimated(1e6);
        assert_eq!(network.bitrate(), 800_000, "the queue has only just gone");
        after(&mut network, &[10; WARY]);
        assert_eq!(network.bitrate(), 800_000, "that it is gone does not make the network faster");
        network.estimated(5e5);
        assert_eq!(network.bitrate(), 800_000);
        network.estimated(3e6);
        assert_eq!(network.bitrate(), 2_400_000);
    }

    #[test]
    fn heavy_loss_counts_without_a_queue() {
        let mut network = Network::new(15e6);
        network.estimated(2e6);
        assert_eq!(network.measured(Duration::from_millis(10), 0.02), None);
        assert_eq!(network.bitrate(), 12_000_000);
        assert_eq!(network.measured(Duration::from_millis(10), 0.3), None, "there is no queue to empty");
        assert_eq!(network.bitrate(), 1_600_000);
    }

    #[test]
    fn an_overflowing_queue_gets_time_to_empty_and_then_less_to_carry() {
        let ms = Duration::from_millis;
        let mut network = Network::new(10e6);
        after(&mut network, &[170; START - 2]);
        assert_eq!(network.measured(ms(420), 0.2), None, "str0m's first probes");
        assert_eq!(network.measured(ms(370), 0.05), None, "a queue alone may still empty");
        assert_eq!(network.measured(ms(420), 0.2).map(|pause| pause.as_millis()), Some(249));
        assert!(network.is_restarting());
        assert_eq!(network.restart(), RESTART_ESTIMATE);
        assert_eq!(network.bitrate(), 800_000);
        network.estimated(1e5);
        assert!(network.is_estimate_believed(), "or the keyframe leaves all at once");
        for _ in 1..RESTART {
            assert_eq!(network.measured(ms(420), 0.8), None, "still the same loss");
        }
        assert!(network.measured(ms(420), 0.2).is_some(), "the keyframe was lost too");
        after(&mut network, &[170; RESTART]);
        assert!(!network.is_restarting());
    }

    #[test]
    fn a_deep_queue_is_not_waited_for_twice() {
        let mut network = Network::new(10e6);
        after(&mut network, &[20; START]);
        let mut pauses = |times, trip| {
            (0..times).filter_map(|_| network.measured(Duration::from_millis(trip), 0.0)).count()
        };
        assert_eq!([400, 20, 500, 450, 400, 20].map(|trip| pauses(1, trip)), [0; 6], "Wi-Fi");
        let mut pauses = |trip| pauses(100, trip);
        assert_eq!(pauses(250), 0);
        assert_eq!(pauses(400), 1, "after that, it is the route");
        assert_eq!(pauses(900), 1, "it has grown since");
        assert_eq!(pauses(20), 0);
        assert_eq!(pauses(400), 1);
    }

    #[test]
    fn a_longer_route_is_not_taken_for_a_queue_for_ever() {
        let mut network = Network::new(15e6);
        after(&mut network, &[20; 10]);
        after(&mut network, &[120; 3000]);
        network.estimated(2e6);
        assert_eq!(network.bitrate(), 12_000_000);
    }
}
