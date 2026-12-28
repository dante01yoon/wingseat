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
}

impl Network {
    pub fn new(estimate: f64) -> Self {
        let trips = VecDeque::with_capacity(RECENT);
        Self { estimate, carries: estimate, trips, quickest: Duration::MAX, wary: 0 }
    }

    pub fn estimated(&mut self, estimate: f64) {
        self.estimate = estimate;
        self.update();
    }

    /// The latest round trip, and which part of the packets of the last second was lost.
    pub fn measured(&mut self, trip: Duration, loss: f32) {
        self.quickest = self.quickest.saturating_add(self.quickest / 1000).min(trip);
        if self.trips.len() == RECENT {
            self.trips.pop_front();
        }
        self.trips.push_back(trip);
        let is_waiting = self.trips.len() == RECENT && self.trips.iter().all(|&t| t > self.quickest + QUEUE);
        self.wary = if is_waiting || loss > HEAVY_LOSS { WARY } else { self.wary.saturating_sub(1) };
        self.update();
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
    /// them back.
    pub fn is_estimate_believed(&self) -> bool {
        self.estimate >= self.carries.max(LEAST)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(network: &mut Network, trips: &[u64]) -> i64 {
        trips.iter().for_each(|&ms| network.measured(Duration::from_millis(ms), 0.0));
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
        network.measured(Duration::from_millis(10), 0.02);
        assert_eq!(network.bitrate(), 12_000_000);
        network.measured(Duration::from_millis(10), 0.3);
        assert_eq!(network.bitrate(), 1_600_000);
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
