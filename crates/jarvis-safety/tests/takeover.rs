use jarvis_safety::takeover::{PhysicalInput, Takeover};

fn mv(dx: i32, dy: i32) -> PhysicalInput {
    PhysicalInput::Move { dx, dy }
}

#[test]
fn deliberate_movement() {
    let mut t = Takeover::default();
    assert!(!t.feed(mv(20, 0), 0, true));
    assert!(t.feed(mv(20, 0), 100, true));
    let mut t = Takeover::default();
    let mut hit = false;
    for i in 0..50 {
        hit |= t.feed(mv(1, 0), i * 8, true);
    }
    assert!(hit);
}

#[test]
fn jitter_slow_drift_and_disarmed() {
    let mut t = Takeover::default();
    for i in 0..2000 {
        assert!(!t.feed(mv(if i % 2 == 0 { 3 } else { -3 }, 0), i, true));
    }
    let mut t = Takeover::default();
    for i in 0..20 {
        assert!(!t.feed(mv(15, 0), i * 600, true));
    }
    let mut t = Takeover::default();
    assert!(!t.feed(mv(500, 500), 0, false));
    assert!(!t.feed(PhysicalInput::Click, 1, false));
    assert!(!t.feed(mv(5, 0), 2, true));
    assert!(t.feed(PhysicalInput::Click, 3, true));
    assert!(t.feed(mv(i32::MAX, i32::MIN), 4, true));
}

#[test]
fn double_escape() {
    let mut t = Takeover::default();
    assert!(!t.feed(PhysicalInput::Esc, 0, true));
    assert!(t.feed(PhysicalInput::Esc, 400, true));
    assert!(!t.feed(PhysicalInput::Esc, 2000, false));
    assert!(t.feed(PhysicalInput::Esc, 2200, false));
    let mut t = Takeover::default();
    assert!(!t.feed(PhysicalInput::Esc, 0, false));
    assert!(!t.feed(PhysicalInput::Esc, 900, false));
}
