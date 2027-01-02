//! Chat-free, `#![no_std]` room reservation aggregate (`A01`) and pure event-sourced
//! availability projection (`X03`) implementing the `booking.room` contract (`X01`).
//!
//! Compiles with zero database, chat SDK, runtime, or transport dependencies.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

use relega_core::domain::{
    Aggregate, ContractCounterexample, ContractViolationKind, DomainContract, EffectClass,
};

/// Exclusive aggregate namespace reserved for `booking.room` (`X01`).
pub const BOOKING_ROOM_NAMESPACE: u64 = 2001;

/// Static architectural contract for [`RoomReservation`] (`X01` / `X02`).
pub const ROOM_RESERVATION_CONTRACT: DomainContract = DomainContract {
    name: "booking.room",
    namespace: BOOKING_ROOM_NAMESPACE,
    data_owner: "RoomReservation aggregate keyed by room_id (single-writer per room)",
    commands: &["PlaceHold", "Confirm", "Cancel", "Expire"],
    events: &["HoldPlaced", "Confirmed", "Cancelled", "Expired"],
    allowed_effects: &[
        EffectClass::PureStateOnly,
        EffectClass::DurableRevisionTimer,
        EffectClass::DomainFactPublication,
    ],
    invariants: &[
        "RR-INV-1: no overlapping active [slot_start_ms, slot_end_ms) bookings for a room",
        "RR-INV-2: terminal states (Confirmed/Cancelled/Expired) never transition backward",
        "RR-INV-3: Expire(reservation_id, revision, now_ms) frees a held slot at most once",
        "RR-INV-4: authoritative conflict checks run only on aggregate state, never stale views",
    ],
    success_outcome: "HoldPlaced -> Confirmed (or Expire after expires_at_ms frees the slot once)",
    counterexamples: &[
        ContractCounterexample {
            kind: ContractViolationKind::Model,
            id: "RR-CE-MODEL-1",
            scenario: "Overlapping PlaceHold or invalid interval is rejected with zero mutation",
        },
        ContractCounterexample {
            kind: ContractViolationKind::DistributedExecution,
            id: "RR-CE-DIST-1",
            scenario: "Late/replayed Expire with stale revision or mutated command_id payload is rejected",
        },
        ContractCounterexample {
            kind: ContractViolationKind::DataAccess,
            id: "RR-CE-DATA-1",
            scenario: "Cross-tenant confirm or stale projection read cannot bypass room aggregate owner",
        },
    ],
};

/// Lifecycle state of one room reservation entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ReservationStatus {
    /// Temporarily held until `expires_at_ms` unless confirmed or cancelled earlier.
    Held {
        /// Expiration deadline in epoch milliseconds (evaluated via explicit `Expire.now_ms`).
        expires_at_ms: u64,
    },
    /// Confirmed booking; immune to hold expiration.
    Confirmed,
    /// Explicitly cancelled; slot is free again.
    Cancelled,
    /// Hold expired via [`ReservationCommand::Expire`]; slot is free again.
    Expired,
}

impl ReservationStatus {
    /// True when this reservation currently occupies its time slot.
    #[must_use]
    pub const fn occupies_slot(self) -> bool {
        matches!(self, Self::Held { .. } | Self::Confirmed)
    }
}

/// Authoritative record of one reservation inside [`RoomReservation`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ReservationRecord {
    /// Unique reservation identifier within the room.
    pub reservation_id: String,
    /// Owning customer/tenant identifier.
    pub tenant_id: String,
    /// Half-open slot start timestamp (inclusive, ms).
    pub slot_start_ms: u64,
    /// Half-open slot end timestamp (exclusive, ms).
    pub slot_end_ms: u64,
    /// Current reservation status.
    pub status: ReservationStatus,
    /// Monotonic reservation revision incremented on every state transition.
    pub revision: u64,
}

/// Authoritative aggregate state for a single bookable room.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RoomReservation {
    /// All reservations recorded for this room keyed by `reservation_id`.
    pub reservations: BTreeMap<String, ReservationRecord>,
    /// Monotonic room revision incremented on every committed event.
    pub revision: u64,
}

impl RoomReservation {
    /// Find an active (`Held` or `Confirmed`) reservation overlapping `[start_ms, end_ms)`.
    #[must_use]
    pub fn find_overlap(&self, start_ms: u64, end_ms: u64) -> Option<&ReservationRecord> {
        self.reservations.values().find(|rec| {
            rec.status.occupies_slot()
                && intervals_overlap(rec.slot_start_ms, rec.slot_end_ms, start_ms, end_ms)
        })
    }

    /// Count currently active (`Held` or `Confirmed`) reservations in this room.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.reservations
            .values()
            .filter(|r| r.status.occupies_slot())
            .count()
    }
}

/// Commands accepted by [`RoomReservation`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ReservationCommand {
    /// Place a temporary hold on half-open interval `[slot_start_ms, slot_end_ms)`.
    PlaceHold {
        /// Requesting tenant/client ID.
        tenant_id: String,
        /// Unique reservation identifier.
        reservation_id: String,
        /// Slot start timestamp (ms).
        slot_start_ms: u64,
        /// Slot end timestamp (ms).
        slot_end_ms: u64,
        /// Hold expiration timestamp (ms).
        expires_at_ms: u64,
    },
    /// Confirm an active hold if owned by `tenant_id` and at `expected_revision`.
    Confirm {
        /// Requesting tenant/client ID.
        tenant_id: String,
        /// Target reservation identifier.
        reservation_id: String,
        /// Expected reservation revision fence.
        expected_revision: u64,
    },
    /// Cancel a held or confirmed reservation owned by `tenant_id`.
    Cancel {
        /// Requesting tenant/client ID.
        tenant_id: String,
        /// Target reservation identifier.
        reservation_id: String,
        /// Expected reservation revision fence.
        expected_revision: u64,
    },
    /// Explicit timer-driven expiration command carrying revision fence and logical `now_ms`.
    Expire {
        /// Target reservation identifier.
        reservation_id: String,
        /// Revision recorded when the hold was placed.
        expected_revision: u64,
        /// Controlled logical clock timestamp (ms).
        now_ms: u64,
    },
}

/// Immutable domain facts emitted by [`RoomReservation::decide`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ReservationEvent {
    /// Hold placed on `[slot_start_ms, slot_end_ms)` until `expires_at_ms`.
    HoldPlaced {
        /// Owning tenant ID.
        tenant_id: String,
        /// Reservation identifier.
        reservation_id: String,
        /// Slot start (ms).
        slot_start_ms: u64,
        /// Slot end (ms).
        slot_end_ms: u64,
        /// Hold expiration timestamp (ms).
        expires_at_ms: u64,
        /// Initial reservation revision (`1`).
        revision: u64,
    },
    /// Hold confirmed.
    Confirmed {
        /// Reservation identifier.
        reservation_id: String,
        /// New reservation revision.
        revision: u64,
    },
    /// Reservation cancelled.
    Cancelled {
        /// Reservation identifier.
        reservation_id: String,
        /// New reservation revision.
        revision: u64,
    },
    /// Hold expired and slot released.
    Expired {
        /// Reservation identifier.
        reservation_id: String,
        /// New reservation revision.
        revision: u64,
    },
}

/// Deterministic domain refusals returned by [`RoomReservation::decide`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ReservationRejection {
    /// `slot_start_ms >= slot_end_ms` or empty identifiers.
    InvalidInterval,
    /// Another active reservation already covers part of `[slot_start_ms, slot_end_ms)`.
    OverlappingSlot {
        /// Existing conflicting reservation ID.
        conflicting_reservation_id: String,
    },
    /// Reservation identifier already exists in this room.
    DuplicateReservationId,
    /// Referenced reservation does not exist.
    NotFound,
    /// Caller `tenant_id` does not own the reservation.
    WrongTenant,
    /// Reservation is no longer in `Held` status (already confirmed, cancelled, or expired).
    NotHeld,
    /// Reservation is already terminal (`Cancelled` or `Expired`).
    AlreadyTerminal,
    /// Supplied `expected_revision` does not match the reservation's current revision.
    StaleRevision {
        /// Caller-expected revision.
        expected: u64,
        /// Current authoritative revision.
        actual: u64,
    },
    /// `Expire` arrived before `expires_at_ms`.
    NotYetExpired {
        /// Supplied logical clock timestamp.
        now_ms: u64,
        /// Hold deadline.
        expires_at_ms: u64,
    },
}

impl Aggregate for RoomReservation {
    type Command = ReservationCommand;
    type Event = ReservationEvent;
    type Rejection = ReservationRejection;

    #[expect(
        clippy::too_many_lines,
        reason = "exhaustive single-dispatch decision table for PlaceHold, Confirm, Cancel, and Expire"
    )]
    fn decide(&self, command: &Self::Command) -> Result<Self::Event, Self::Rejection> {
        match command {
            ReservationCommand::PlaceHold {
                tenant_id,
                reservation_id,
                slot_start_ms,
                slot_end_ms,
                expires_at_ms,
            } => {
                if tenant_id.trim().is_empty()
                    || reservation_id.trim().is_empty()
                    || slot_start_ms >= slot_end_ms
                {
                    return Err(ReservationRejection::InvalidInterval);
                }
                if self.reservations.contains_key(reservation_id) {
                    return Err(ReservationRejection::DuplicateReservationId);
                }
                if let Some(conflict) = self.find_overlap(*slot_start_ms, *slot_end_ms) {
                    return Err(ReservationRejection::OverlappingSlot {
                        conflicting_reservation_id: conflict.reservation_id.clone(),
                    });
                }
                Ok(ReservationEvent::HoldPlaced {
                    tenant_id: tenant_id.clone(),
                    reservation_id: reservation_id.clone(),
                    slot_start_ms: *slot_start_ms,
                    slot_end_ms: *slot_end_ms,
                    expires_at_ms: *expires_at_ms,
                    revision: 1,
                })
            }
            ReservationCommand::Confirm {
                tenant_id,
                reservation_id,
                expected_revision,
            } => {
                let rec = self
                    .reservations
                    .get(reservation_id)
                    .ok_or(ReservationRejection::NotFound)?;
                if rec.tenant_id != *tenant_id {
                    return Err(ReservationRejection::WrongTenant);
                }
                if rec.revision != *expected_revision {
                    return Err(ReservationRejection::StaleRevision {
                        expected: *expected_revision,
                        actual: rec.revision,
                    });
                }
                if !matches!(rec.status, ReservationStatus::Held { .. }) {
                    return Err(ReservationRejection::NotHeld);
                }
                Ok(ReservationEvent::Confirmed {
                    reservation_id: reservation_id.clone(),
                    revision: rec.revision.saturating_add(1),
                })
            }
            ReservationCommand::Cancel {
                tenant_id,
                reservation_id,
                expected_revision,
            } => {
                let rec = self
                    .reservations
                    .get(reservation_id)
                    .ok_or(ReservationRejection::NotFound)?;
                if rec.tenant_id != *tenant_id {
                    return Err(ReservationRejection::WrongTenant);
                }
                if rec.revision != *expected_revision {
                    return Err(ReservationRejection::StaleRevision {
                        expected: *expected_revision,
                        actual: rec.revision,
                    });
                }
                if !rec.status.occupies_slot() {
                    return Err(ReservationRejection::AlreadyTerminal);
                }
                Ok(ReservationEvent::Cancelled {
                    reservation_id: reservation_id.clone(),
                    revision: rec.revision.saturating_add(1),
                })
            }
            ReservationCommand::Expire {
                reservation_id,
                expected_revision,
                now_ms,
            } => {
                let rec = self
                    .reservations
                    .get(reservation_id)
                    .ok_or(ReservationRejection::NotFound)?;
                if rec.revision != *expected_revision {
                    return Err(ReservationRejection::StaleRevision {
                        expected: *expected_revision,
                        actual: rec.revision,
                    });
                }
                let ReservationStatus::Held { expires_at_ms } = rec.status else {
                    return Err(ReservationRejection::NotHeld);
                };
                if *now_ms < expires_at_ms {
                    return Err(ReservationRejection::NotYetExpired {
                        now_ms: *now_ms,
                        expires_at_ms,
                    });
                }
                Ok(ReservationEvent::Expired {
                    reservation_id: reservation_id.clone(),
                    revision: rec.revision.saturating_add(1),
                })
            }
        }
    }

    fn evolve(&self, event: &Self::Event) -> Self {
        let mut next = self.clone();
        next.revision = next.revision.saturating_add(1);
        match event {
            ReservationEvent::HoldPlaced {
                tenant_id,
                reservation_id,
                slot_start_ms,
                slot_end_ms,
                expires_at_ms,
                revision,
            } => {
                next.reservations.insert(
                    reservation_id.clone(),
                    ReservationRecord {
                        reservation_id: reservation_id.clone(),
                        tenant_id: tenant_id.clone(),
                        slot_start_ms: *slot_start_ms,
                        slot_end_ms: *slot_end_ms,
                        status: ReservationStatus::Held {
                            expires_at_ms: *expires_at_ms,
                        },
                        revision: *revision,
                    },
                );
            }
            ReservationEvent::Confirmed {
                reservation_id,
                revision,
            } => {
                if let Some(rec) = next.reservations.get_mut(reservation_id) {
                    rec.status = ReservationStatus::Confirmed;
                    rec.revision = *revision;
                }
            }
            ReservationEvent::Cancelled {
                reservation_id,
                revision,
            } => {
                if let Some(rec) = next.reservations.get_mut(reservation_id) {
                    rec.status = ReservationStatus::Cancelled;
                    rec.revision = *revision;
                }
            }
            ReservationEvent::Expired {
                reservation_id,
                revision,
            } => {
                if let Some(rec) = next.reservations.get_mut(reservation_id) {
                    rec.status = ReservationStatus::Expired;
                    rec.revision = *revision;
                }
            }
        }
        next
    }
}

/// Pure read-model entry representing one currently occupied slot in [`AvailabilityProjection`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct OccupiedSlot {
    /// Owning room identifier.
    pub room_id: String,
    /// Reservation identifier.
    pub reservation_id: String,
    /// Half-open start timestamp (ms).
    pub slot_start_ms: u64,
    /// Half-open end timestamp (ms).
    pub slot_end_ms: u64,
    /// True once confirmed; false while temporarily held.
    pub confirmed: bool,
}

/// Side-effect-free, duplicate-safe event-sourced availability read model (`X03`).
///
/// Built exclusively by folding committed `(room_id, stream_position, ReservationEvent)` facts.
/// Replaying duplicate `(room_id, stream_position)` events is strictly idempotent and never
/// distorts remaining room availability.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AvailabilityProjection {
    /// Configured bookable rooms tracked by this read model.
    rooms: BTreeSet<String>,
    /// Applied `(room_id, stream_position)` markers guaranteeing idempotent replay.
    applied_positions: BTreeSet<(String, u64)>,
    /// Currently occupied slots keyed by `(room_id, reservation_id)`.
    occupied: BTreeMap<(String, String), OccupiedSlot>,
}

impl AvailabilityProjection {
    /// Create an availability projection tracking the given `rooms`.
    #[must_use]
    pub fn with_rooms<I, S>(rooms: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            rooms: rooms.into_iter().map(Into::into).collect(),
            applied_positions: BTreeSet::new(),
            occupied: BTreeMap::new(),
        }
    }

    /// Fold one committed `(room_id, stream_position, event)` fact into the projection.
    ///
    /// Returns `true` if newly applied, or `false` if `(room_id, stream_position)` was already
    /// processed (duplicate delivery is a guaranteed no-op).
    pub fn apply(&mut self, room_id: &str, stream_position: u64, event: &ReservationEvent) -> bool {
        let key = (String::from(room_id), stream_position);
        if !self.applied_positions.insert(key) {
            return false;
        }
        self.rooms.insert(String::from(room_id));
        match event {
            ReservationEvent::HoldPlaced {
                reservation_id,
                slot_start_ms,
                slot_end_ms,
                ..
            } => {
                self.occupied.insert(
                    (String::from(room_id), reservation_id.clone()),
                    OccupiedSlot {
                        room_id: String::from(room_id),
                        reservation_id: reservation_id.clone(),
                        slot_start_ms: *slot_start_ms,
                        slot_end_ms: *slot_end_ms,
                        confirmed: false,
                    },
                );
            }
            ReservationEvent::Confirmed { reservation_id, .. } => {
                if let Some(slot) = self
                    .occupied
                    .get_mut(&(String::from(room_id), reservation_id.clone()))
                {
                    slot.confirmed = true;
                }
            }
            ReservationEvent::Cancelled { reservation_id, .. }
            | ReservationEvent::Expired { reservation_id, .. } => {
                self.occupied
                    .remove(&(String::from(room_id), reservation_id.clone()));
            }
        }
        true
    }

    /// Rebuild a brand-new projection purely from an ordered (or duplicate-containing) event log.
    #[must_use]
    pub fn rebuild<'a, R, S, E>(rooms: R, history: E) -> Self
    where
        R: IntoIterator<Item = S>,
        S: Into<String>,
        E: IntoIterator<Item = (&'a str, u64, &'a ReservationEvent)>,
    {
        let mut proj = Self::with_rooms(rooms);
        for (room_id, pos, ev) in history {
            let _ = proj.apply(room_id, pos, ev);
        }
        proj
    }

    /// Pure read query: returns `true` when `room_id` is free over `[slot_start_ms, slot_end_ms)`.
    #[must_use]
    pub fn is_room_available(&self, room_id: &str, slot_start_ms: u64, slot_end_ms: u64) -> bool {
        if !self.rooms.contains(room_id) || slot_start_ms >= slot_end_ms {
            return false;
        }
        !self.occupied.values().any(|slot| {
            slot.room_id == room_id
                && intervals_overlap(
                    slot.slot_start_ms,
                    slot.slot_end_ms,
                    slot_start_ms,
                    slot_end_ms,
                )
        })
    }

    /// Pure read query: sorted list of rooms available over `[slot_start_ms, slot_end_ms)`.
    #[must_use]
    pub fn available_rooms(&self, slot_start_ms: u64, slot_end_ms: u64) -> Vec<String> {
        if slot_start_ms >= slot_end_ms {
            return Vec::new();
        }
        self.rooms
            .iter()
            .filter(|room_id| self.is_room_available(room_id, slot_start_ms, slot_end_ms))
            .cloned()
            .collect()
    }

    /// Pure read query: count of currently available rooms for `[slot_start_ms, slot_end_ms)`.
    #[must_use]
    pub fn remaining_capacity(&self, slot_start_ms: u64, slot_end_ms: u64) -> usize {
        self.available_rooms(slot_start_ms, slot_end_ms).len()
    }

    /// Pure read query: all currently occupied slots across all tracked rooms.
    #[must_use]
    pub fn occupied_slots(&self) -> Vec<&OccupiedSlot> {
        self.occupied.values().collect()
    }
}

const fn intervals_overlap(a_start: u64, a_end: u64, b_start: u64, b_end: u64) -> bool {
    a_start < b_end && b_start < a_end
}
