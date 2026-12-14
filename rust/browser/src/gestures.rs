//! Gesture recognition in CSS pixels. Only projections and anchors use backing pixels.
use crate::{Dpi, Point, Transform};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Contact {
    pub id: i32,
    pub client: Point,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Phase {
    Start,
    Move,
    End,
}

#[derive(Default, Debug)]
pub(crate) enum Gesture {
    #[default]
    Idle,
    PossibleTap {
        initial: Point,
        last: Contact,
    },
    Pan {
        anchor: Point,
        last: Contact,
    },
    Pinch {
        anchor: Point,
        a: Contact,
        b: Contact,
    },
}

impl Gesture {
    pub fn active(&self) -> bool {
        matches!(self, Self::Pan { .. } | Self::Pinch { .. })
    }

    /// Apply one batch of changed touches or a single mouse contact.
    /// A completed tap returns its original position in backing pixels.
    pub fn handle(
        &mut self,
        phase: Phase,
        changed: &[Contact],
        transform: &mut Transform,
        dpi: Dpi,
        origin: Point,
    ) -> Option<Point> {
        let screen = |p| dpi.relative(p, origin);
        let inverse = transform.inverse()?;
        let map = |p| inverse.apply(screen(p));
        let find = |id| changed.iter().copied().find(|p| p.id == id);
        match phase {
            Phase::Start => {
                let (a, b) = match (changed, &*self) {
                    ([a, b, ..], _) => (*a, *b),
                    ([b], Self::PossibleTap { last, .. } | Self::Pan { last, .. })
                        if last.id != b.id =>
                    {
                        (*last, *b)
                    }
                    ([p], Self::Idle) => {
                        *self = Self::PossibleTap {
                            initial: p.client,
                            last: *p,
                        };
                        return None;
                    }
                    _ => return None,
                };
                *self = Self::Pinch {
                    anchor: map((a.client + b.client) / 2.),
                    a,
                    b,
                };
            }
            Phase::Move => match self {
                Self::Idle => {}
                Self::PossibleTap { initial, last } => {
                    *last = find(last.id)?;
                    if initial.distance(last.client) > 5. {
                        *self = Self::Pan {
                            anchor: map(*initial),
                            last: Contact {
                                id: last.id,
                                client: *initial,
                            },
                        };
                    }
                }
                Self::Pan { anchor, last } => {
                    *last = find(last.id)?;
                    *transform = transform.pan(*anchor, screen(last.client))?;
                }
                Self::Pinch { anchor, a, b } => {
                    let before = a.client.distance(b.client);
                    *a = find(a.id).unwrap_or(*a);
                    *b = find(b.id).unwrap_or(*b);
                    let distance = a.client.distance(b.client);
                    let ratio = if before > 0. { distance / before } else { 1. };
                    *transform =
                        transform.pinch(*anchor, screen((a.client + b.client) / 2.), ratio, dpi)?;
                }
            },
            Phase::End => match self {
                Self::Idle => {}
                Self::PossibleTap { initial, last } => {
                    find(last.id)?;
                    let tap = screen(*initial);
                    *self = Self::Idle;
                    return Some(tap);
                }
                Self::Pan { last, .. } => {
                    find(last.id)?;
                    *self = Self::Idle;
                }
                Self::Pinch { a, b, .. } => {
                    let last = match (find(a.id), find(b.id)) {
                        (Some(_), None) => *b,
                        (None, Some(_)) => *a,
                        (Some(_), Some(_)) => {
                            *self = Self::Idle;
                            return None;
                        }
                        (None, None) => return None,
                    };
                    *self = Self::Pan {
                        anchor: map(last.client),
                        last,
                    };
                }
            },
        }
        None
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn finger(id: i32, x: f64, y: f64) -> Contact {
        Contact {
            id,
            client: Point::new(x, y),
        }
    }

    fn input(
        g: &mut Gesture,
        t: &mut Transform,
        phase: Phase,
        contacts: &[Contact],
    ) -> Option<Point> {
        g.handle(phase, contacts, t, Dpi::Device(2.), Point::new(10., 20.))
    }

    #[test]
    fn tap_uses_initial_position_inclusive_five_css_pixels() {
        let mut g = Gesture::default();
        let mut t = Transform::default();
        input(&mut g, &mut t, Phase::Start, &[finger(3, 15., 24.)]);
        input(&mut g, &mut t, Phase::Move, &[finger(3, 18., 28.)]);
        assert!(!g.active());
        assert_eq!(
            input(&mut g, &mut t, Phase::End, &[finger(4, 0., 0.)]),
            None
        );
        assert_eq!(
            input(&mut g, &mut t, Phase::End, &[finger(3, 18., 28.)]),
            Some(Point::new(10., 8.))
        );
    }

    #[test]
    fn crossing_threshold_only_starts_pan() {
        let mut g = Gesture::default();
        let mut t = Transform::default().scale(3., 3.);
        input(&mut g, &mut t, Phase::Start, &[finger(0, 10., 20.)]);
        input(&mut g, &mut t, Phase::Move, &[finger(0, 16., 20.)]);
        assert!(g.active());
        assert_eq!(t.apply(Point::default()), Point::default());
        input(&mut g, &mut t, Phase::Move, &[finger(0, 25., 17.)]);
        assert_eq!(t.apply(Point::default()), Point::new(30., -6.));
        assert_eq!(
            input(&mut g, &mut t, Phase::End, &[finger(0, 25., 17.)]),
            None
        );
        assert!(!g.active());
    }

    #[test]
    fn changed_contacts_upgrade_pan_and_continue_with_survivor() {
        let mut g = Gesture::default();
        let mut t = Transform::default();
        for (phase, finger) in [
            (Phase::Start, finger(5, 10., 20.)),
            (Phase::Move, finger(5, 16., 20.)),
            (Phase::Move, finger(5, 20., 20.)),
            (Phase::Start, finger(9, 40., 20.)),
        ] {
            input(&mut g, &mut t, phase, &[finger]);
        }
        let anchor = t.inverse().unwrap().apply(Point::new(40., 0.));
        input(&mut g, &mut t, Phase::Move, &[finger(9, 60., 20.)]);
        assert_eq!(t.tracked_scale().x, 2.);
        assert_eq!(t.apply(anchor), Point::new(60., 0.));
        input(&mut g, &mut t, Phase::End, &[finger(5, 20., 20.)]);
        input(&mut g, &mut t, Phase::Move, &[finger(9, 60., 25.)]);
        assert_eq!(t.apply(anchor), Point::new(60., 10.));
        input(&mut g, &mut t, Phase::End, &[finger(9, 60., 25.)]);
        assert!(!g.active());
    }

    #[test]
    fn pinch_clamps_incrementally_and_releases_both_contacts() {
        let mut g = Gesture::default();
        let mut t = Transform::default();
        let pair = |x| [finger(1, 10., 20.), finger(2, x, 20.)];
        input(&mut g, &mut t, Phase::Start, &pair(11.));
        input(&mut g, &mut t, Phase::Move, &pair(510.));
        assert_eq!(t.tracked_scale().x, 180.);
        input(&mut g, &mut t, Phase::Move, &pair(260.));
        assert_eq!(t.tracked_scale().x, 90.);
        input(&mut g, &mut t, Phase::End, &pair(260.));
        assert!(!g.active());
    }
}
