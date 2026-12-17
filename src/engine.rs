use crate::config::{Action, ExecutionMode, ResolvedBinding};
use rdev::{Button, Key};
use std::time::{Duration, Instant};

struct Playback {
    binding: ResolvedBinding,
    active: bool,
    button_down: bool,
    cursor: usize,
    due: Instant,
    held: Vec<Key>,
    repeats: Vec<RepeatPlayback>,
}

struct RepeatPlayback {
    next_press: Instant,
    release_due: Instant,
    held: bool,
}

#[derive(Clone, Copy)]
enum KeySource {
    Sequence,
    Repeat(usize),
}

/// One scheduler owns all playback state, so stopping a binding cancels every task.
pub struct Engine {
    playbacks: Vec<Playback>,
}
impl Engine {
    pub fn new(bindings: Vec<ResolvedBinding>, now: Instant) -> Self {
        Self {
            playbacks: bindings
                .into_iter()
                .map(|binding| {
                    let repeats = binding
                        .repeats
                        .iter()
                        .map(|_| RepeatPlayback {
                            next_press: now,
                            release_due: now,
                            held: false,
                        })
                        .collect();
                    Playback {
                        binding,
                        active: false,
                        button_down: false,
                        cursor: 0,
                        due: now,
                        held: vec![],
                        repeats,
                    }
                })
                .collect(),
        }
    }
    pub fn button(
        &mut self,
        button: Button,
        down: bool,
        now: Instant,
        emit: &mut impl FnMut(Key, bool) -> Result<(), String>,
    ) -> Result<(), String> {
        let Some(i) = self
            .playbacks
            .iter()
            .position(|p| p.binding.button == button)
        else {
            return Ok(());
        };
        let p = &mut self.playbacks[i];
        if p.button_down == down {
            return Ok(());
        }
        p.button_down = down;
        p.active = match p.binding.mode {
            ExecutionMode::Hold => down,
            ExecutionMode::Toggle if down => !p.active,
            ExecutionMode::Toggle => return Ok(()),
        };
        if !p.active {
            return self.release(i, emit);
        }
        p.cursor = 0;
        p.due = now;
        for repeat in &mut p.repeats {
            repeat.next_press = now;
        }
        Ok(())
    }
    fn is_held(&self, key: Key) -> bool {
        self.playbacks.iter().any(|p| {
            p.held.contains(&key)
                || p.repeats
                    .iter()
                    .zip(&p.binding.repeats)
                    .any(|(state, repeat)| state.held && repeat.key == key)
        })
    }
    fn set_held(&mut self, i: usize, source: KeySource, key: Key, down: bool) {
        match source {
            KeySource::Sequence => {
                let held = &mut self.playbacks[i].held;
                if down {
                    if !held.contains(&key) {
                        held.push(key);
                    }
                } else {
                    held.retain(|k| *k != key);
                }
            }
            KeySource::Repeat(j) => self.playbacks[i].repeats[j].held = down,
        }
    }
    fn key(
        &mut self,
        i: usize,
        source: KeySource,
        key: Key,
        down: bool,
        emit: &mut impl FnMut(Key, bool) -> Result<(), String>,
    ) -> Result<(), String> {
        let already_held = self.is_held(key);
        self.set_held(i, source, key, down);
        if down {
            if !already_held {
                emit(key, true)?;
            }
        } else if !self.is_held(key) {
            if let Err(e) = emit(key, false) {
                // Preserve ownership so stop() can retry a failed key release.
                self.set_held(i, source, key, true);
                return Err(e);
            }
        }
        Ok(())
    }
    fn release(
        &mut self,
        i: usize,
        emit: &mut impl FnMut(Key, bool) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut first_error = None;
        for key in self.playbacks[i].held.clone() {
            if let Err(e) = self.key(i, KeySource::Sequence, key, false, emit) {
                first_error.get_or_insert(e);
            }
        }
        for j in 0..self.playbacks[i].repeats.len() {
            if self.playbacks[i].repeats[j].held {
                let key = self.playbacks[i].binding.repeats[j].key;
                if let Err(e) = self.key(i, KeySource::Repeat(j), key, false, emit) {
                    first_error.get_or_insert(e);
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }
    pub fn stop(
        &mut self,
        emit: &mut impl FnMut(Key, bool) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut first_error = None;
        for i in 0..self.playbacks.len() {
            self.playbacks[i].active = false;
            self.playbacks[i].button_down = false;
            if let Err(e) = self.release(i, emit) {
                first_error.get_or_insert(e);
            }
        }
        first_error.map_or(Ok(()), Err)
    }
    pub fn next_deadline(&self) -> Option<Instant> {
        self.playbacks
            .iter()
            .filter(|p| p.active)
            .flat_map(|p| {
                let sequence = (!p.binding.actions.is_empty()).then_some(p.due);
                let repeats =
                    p.repeats
                        .iter()
                        .map(|r| if r.held { r.release_due } else { r.next_press });
                sequence.into_iter().chain(repeats)
            })
            .min()
    }
    pub fn tick(
        &mut self,
        now: Instant,
        emit: &mut impl FnMut(Key, bool) -> Result<(), String>,
    ) -> Result<(), String> {
        for i in 0..self.playbacks.len() {
            // Bound work per tick so long zero-delay recordings cannot starve mouse releases.
            for _ in 0..128 {
                let p = &mut self.playbacks[i];
                if !p.active || p.due > now || p.binding.actions.is_empty() {
                    break;
                }
                if p.cursor == p.binding.actions.len() {
                    p.cursor = 0;
                }
                let action = p.binding.actions[p.cursor];
                p.cursor += 1;
                match action {
                    Action::Wait(ms) => {
                        p.due = now + Duration::from_millis(ms);
                    }
                    Action::Key(key, down) => {
                        self.key(i, KeySource::Sequence, key, down, emit)?;
                    }
                }
            }
            if !self.playbacks[i].active {
                continue;
            }
            for j in 0..self.playbacks[i].repeats.len() {
                let repeat = self.playbacks[i].binding.repeats[j];
                if self.playbacks[i].repeats[j].held
                    && self.playbacks[i].repeats[j].release_due <= now
                {
                    self.key(i, KeySource::Repeat(j), repeat.key, false, emit)?;
                }
                let state = &mut self.playbacks[i].repeats[j];
                if !state.held && state.next_press <= now {
                    let period = Duration::from_millis(repeat.interval_ms);
                    // Skip missed periods instead of sending a burst after a delayed tick.
                    let overdue = now.duration_since(state.next_press).as_nanos();
                    let phase = Duration::from_nanos((overdue % period.as_nanos()) as u64);
                    state.next_press = now + period - phase;
                    state.release_due = now + Duration::from_millis(repeat.press_ms);
                    self.key(i, KeySource::Repeat(j), repeat.key, true, emit)?;
                    if repeat.press_ms == 0 {
                        self.key(i, KeySource::Repeat(j), repeat.key, false, emit)?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ResolvedRepeat;
    fn binding(button: Button) -> ResolvedBinding {
        ResolvedBinding {
            button,
            mode: ExecutionMode::Hold,
            actions: vec![
                Action::Key(Key::KeyA, true),
                Action::Wait(500),
                Action::Key(Key::KeyA, false),
                Action::Wait(100),
            ],
            repeats: vec![],
        }
    }
    #[test]
    fn zero_duration_overrides_yield_between_cycles() {
        let config = crate::config::Config::parse(
            "[[bindings]]\nmouse_button='Left'\nkeys=[{key='a',press_ms=0,delay_ms=0}]",
        )
        .unwrap();
        let now = Instant::now();
        let mut engine = Engine::new(config.resolve().unwrap(), now);
        let mut events = vec![];
        let mut emit = |key, down| {
            events.push((key, down));
            Ok(())
        };
        engine.button(Button::Left, true, now, &mut emit).unwrap();
        engine.tick(now, &mut emit).unwrap();
        engine.tick(now, &mut emit).unwrap();
        assert_eq!(events, [(Key::KeyA, true), (Key::KeyA, false)]);
    }

    #[test]
    fn release_and_repress_cancels_old_cycle() {
        let now = Instant::now();
        let mut e = Engine::new(vec![binding(Button::Left)], now);
        let mut events = vec![];
        let mut out = |k, d| {
            events.push((k, d));
            Ok(())
        };
        e.button(Button::Left, true, now, &mut out).unwrap();
        e.tick(now, &mut out).unwrap();
        e.button(Button::Left, false, now, &mut out).unwrap();
        e.button(Button::Left, true, now, &mut out).unwrap();
        e.tick(now, &mut out).unwrap();
        e.stop(&mut out).unwrap();
        assert_eq!(
            events,
            vec![
                (Key::KeyA, true),
                (Key::KeyA, false),
                (Key::KeyA, true),
                (Key::KeyA, false)
            ]
        );
    }
    #[test]
    fn overlapping_bindings_do_not_release_each_others_keys() {
        let now = Instant::now();
        let mut e = Engine::new(vec![binding(Button::Left), binding(Button::Right)], now);
        let mut events = vec![];
        let mut out = |k, d| {
            events.push((k, d));
            Ok(())
        };
        e.button(Button::Left, true, now, &mut out).unwrap();
        e.button(Button::Right, true, now, &mut out).unwrap();
        e.tick(now, &mut out).unwrap();
        e.button(Button::Left, false, now, &mut out).unwrap();
        e.button(Button::Right, false, now, &mut out).unwrap();
        assert_eq!(events, vec![(Key::KeyA, true), (Key::KeyA, false)]);
    }
    #[test]
    fn toggle_uses_press_edges_and_keeps_running_after_release() {
        let start = Instant::now();
        let mut binding = binding(Button::Left);
        binding.mode = ExecutionMode::Toggle;
        let mut engine = Engine::new(vec![binding], start);
        let mut events = vec![];
        for (ms, button) in [
            (0, Some(true)),
            (100, Some(true)),
            (200, Some(false)),
            (500, None),
            (600, None),
            (700, Some(true)),
            (701, Some(true)),
            (702, Some(false)),
            (1200, None),
        ] {
            let now = start + Duration::from_millis(ms);
            let mut out = |key, down| {
                events.push((ms, key, down));
                Ok(())
            };
            if let Some(down) = button {
                engine.button(Button::Left, down, now, &mut out).unwrap();
            }
            engine.tick(now, &mut out).unwrap();
        }
        assert_eq!(
            events,
            vec![
                (0, Key::KeyA, true),
                (500, Key::KeyA, false),
                (600, Key::KeyA, true),
                (700, Key::KeyA, false),
            ]
        );
    }
    #[test]
    fn hold_and_toggle_bindings_preserve_each_others_shared_keys() {
        let start = Instant::now();
        let mut toggle = binding(Button::Left);
        toggle.mode = ExecutionMode::Toggle;
        let mut engine = Engine::new(vec![toggle, binding(Button::Right)], start);
        let mut events = vec![];
        for (ms, button, down) in [
            (0, Button::Left, true),
            (0, Button::Right, true),
            (1, Button::Left, false),
            (100, Button::Left, true),
            (150, Button::Left, false),
            (200, Button::Right, false),
            (300, Button::Left, true),
            (300, Button::Right, true),
            (301, Button::Left, false),
            (350, Button::Right, false),
            (400, Button::Left, true),
        ] {
            let now = start + Duration::from_millis(ms);
            let mut out = |key, down| {
                events.push((ms, key, down));
                Ok(())
            };
            engine.button(button, down, now, &mut out).unwrap();
            engine.tick(now, &mut out).unwrap();
        }
        assert_eq!(
            events,
            vec![
                (0, Key::KeyA, true),
                (200, Key::KeyA, false),
                (300, Key::KeyA, true),
                (400, Key::KeyA, false),
            ]
        );
    }
    fn repeat_binding() -> ResolvedBinding {
        ResolvedBinding {
            button: Button::Left,
            mode: ExecutionMode::Hold,
            actions: vec![],
            repeats: vec![
                ResolvedRepeat {
                    key: Key::KeyR,
                    interval_ms: 4000,
                    press_ms: 30,
                },
                ResolvedRepeat {
                    key: Key::KeyT,
                    interval_ms: 10000,
                    press_ms: 30,
                },
            ],
        }
    }
    #[test]
    fn deadlines_track_active_sequences_releases_and_repeats() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut engine = Engine::new(vec![repeat_binding(), binding(Button::Right)], start);
        let mut emit = |_, _| Ok(());
        assert_eq!(engine.next_deadline(), None);
        engine.button(Button::Left, true, start, &mut emit).unwrap();
        assert_eq!(engine.next_deadline(), Some(start));
        engine.tick(start, &mut emit).unwrap();
        assert_eq!(engine.next_deadline(), Some(at(30)));
        engine.tick(at(30), &mut emit).unwrap();
        assert_eq!(engine.next_deadline(), Some(at(4000)));
        engine
            .button(Button::Right, true, at(40), &mut emit)
            .unwrap();
        engine.tick(at(40), &mut emit).unwrap();
        assert_eq!(engine.next_deadline(), Some(at(540)));
        engine
            .button(Button::Right, false, at(50), &mut emit)
            .unwrap();
        assert_eq!(engine.next_deadline(), Some(at(4000)));
        engine.stop(&mut emit).unwrap();
        assert_eq!(engine.next_deadline(), None);
    }

    #[test]
    fn toggle_repeat_stop_and_restart_reset_the_repeat_timer() {
        let start = Instant::now();
        let mut binding = repeat_binding();
        binding.mode = ExecutionMode::Toggle;
        binding.repeats.truncate(1);
        let mut engine = Engine::new(vec![binding], start);
        let mut events = vec![];
        for (ms, button) in [
            (0, Some(true)),
            (1, Some(false)),
            (30, None),
            (4000, None),
            (4005, Some(true)),
            (4006, Some(true)),
            (8000, None),
            (8500, Some(false)),
            (9000, Some(true)),
            (9001, Some(false)),
            (9030, None),
            (12999, None),
            (13000, None),
        ] {
            let now = start + Duration::from_millis(ms);
            let mut out = |key, down| {
                events.push((ms, key, down));
                Ok(())
            };
            if let Some(down) = button {
                engine.button(Button::Left, down, now, &mut out).unwrap();
            }
            engine.tick(now, &mut out).unwrap();
        }
        assert_eq!(
            events,
            vec![
                (0, Key::KeyR, true),
                (30, Key::KeyR, false),
                (4000, Key::KeyR, true),
                (4005, Key::KeyR, false),
                (9000, Key::KeyR, true),
                (9030, Key::KeyR, false),
                (13000, Key::KeyR, true),
            ]
        );
    }
    #[test]
    fn global_stop_cancels_both_modes_and_resets_physical_press_edges() {
        let start = Instant::now();
        let mut toggle = repeat_binding();
        toggle.mode = ExecutionMode::Toggle;
        let mut engine = Engine::new(vec![toggle, binding(Button::Right)], start);
        let mut events = vec![];
        let mut out = |key, down| {
            events.push((key, down));
            Ok(())
        };
        for _ in 0..2 {
            // No mouse-up between these iterations: stop must reset edge tracking.
            engine.button(Button::Left, true, start, &mut out).unwrap();
            engine.button(Button::Right, true, start, &mut out).unwrap();
            engine.tick(start, &mut out).unwrap();
            engine.stop(&mut out).unwrap();
            engine
                .tick(start + Duration::from_secs(10), &mut |_, _| {
                    panic!("A global reset must cancel sequences and repeats")
                })
                .unwrap();
        }
        for key in [Key::KeyA, Key::KeyR, Key::KeyT] {
            assert_eq!(events.iter().filter(|e| **e == (key, true)).count(), 2);
            assert_eq!(events.iter().filter(|e| **e == (key, false)).count(), 2);
        }
    }
    #[test]
    fn repeat_keys_follow_independent_press_to_press_periods() {
        let start = Instant::now();
        let mut engine = Engine::new(vec![repeat_binding()], start);
        let mut events = vec![];
        engine
            .button(Button::Left, true, start, &mut |_, _| Ok(()))
            .unwrap();
        for ms in [0, 30, 3999, 4000, 4030, 8000, 8030, 10000, 10030, 12000] {
            engine
                .tick(start + Duration::from_millis(ms), &mut |key, down| {
                    events.push((ms, key, down));
                    Ok(())
                })
                .unwrap();
        }
        let presses: Vec<_> = events
            .iter()
            .filter_map(|(ms, key, down)| down.then_some((*ms, *key)))
            .collect();
        assert_eq!(
            presses,
            vec![
                (0, Key::KeyR),
                (0, Key::KeyT),
                (4000, Key::KeyR),
                (8000, Key::KeyR),
                (10000, Key::KeyT),
                (12000, Key::KeyR),
            ]
        );
        assert!(events.contains(&(30, Key::KeyR, false)));
        assert!(events.contains(&(30, Key::KeyT, false)));
    }
    #[test]
    fn repeat_release_and_repress_restart_each_timer() {
        let start = Instant::now();
        let mut binding = repeat_binding();
        binding.repeats.truncate(1);
        let mut engine = Engine::new(vec![binding], start);
        let mut events = vec![];
        for (ms, button) in [
            (0, Some(true)),
            (30, None),
            (1000, Some(true)),
            (4000, None),
            (4005, Some(false)),
            (8000, None),
            (9000, Some(true)),
            (9030, None),
            (12999, None),
            (13000, None),
        ] {
            let now = start + Duration::from_millis(ms);
            let mut out = |key, down| {
                events.push((ms, key, down));
                Ok(())
            };
            if let Some(down) = button {
                engine.button(Button::Left, down, now, &mut out).unwrap();
            }
            engine.tick(now, &mut out).unwrap();
        }
        engine
            .stop(&mut |key, down| {
                events.push((13001, key, down));
                Ok(())
            })
            .unwrap();
        assert_eq!(
            events,
            vec![
                (0, Key::KeyR, true),
                (30, Key::KeyR, false),
                (4000, Key::KeyR, true),
                (4005, Key::KeyR, false),
                (9000, Key::KeyR, true),
                (9030, Key::KeyR, false),
                (13000, Key::KeyR, true),
                (13001, Key::KeyR, false),
            ]
        );
    }
    #[test]
    fn sequence_and_repeat_ownership_do_not_release_each_other() {
        let start = Instant::now();
        let mut binding = binding(Button::Left);
        binding.repeats.push(ResolvedRepeat {
            key: Key::KeyA,
            interval_ms: 4000,
            press_ms: 30,
        });
        let mut engine = Engine::new(vec![binding], start);
        let mut events = vec![];
        engine
            .button(Button::Left, true, start, &mut |_, _| Ok(()))
            .unwrap();
        for ms in [0, 30, 499, 500] {
            engine
                .tick(start + Duration::from_millis(ms), &mut |key, down| {
                    events.push((ms, key, down));
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(events, vec![(0, Key::KeyA, true), (500, Key::KeyA, false)]);
    }
    #[test]
    fn delayed_ticks_skip_missed_repeats_and_preserve_phase() {
        let start = Instant::now();
        let mut binding = repeat_binding();
        binding.repeats.truncate(1);
        let mut engine = Engine::new(vec![binding], start);
        let mut events = vec![];
        engine
            .button(Button::Left, true, start, &mut |_, _| Ok(()))
            .unwrap();
        for ms in [0, 30, 12005, 12035, 15999, 16000] {
            engine
                .tick(start + Duration::from_millis(ms), &mut |_, down| {
                    events.push((ms, down));
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(
            events,
            vec![
                (0, true),
                (30, false),
                (12005, true),
                (12035, false),
                (16000, true),
            ]
        );
    }
    #[test]
    fn zero_duration_repeats_are_complete_taps() {
        let start = Instant::now();
        let mut binding = repeat_binding();
        binding.repeats.truncate(1);
        binding.repeats[0].press_ms = 0;
        let mut engine = Engine::new(vec![binding], start);
        let mut events = vec![];
        let mut out = |key, down| {
            events.push((key, down));
            Ok(())
        };
        engine.button(Button::Left, true, start, &mut out).unwrap();
        engine.tick(start, &mut out).unwrap();
        engine
            .tick(start + Duration::from_secs(4), &mut out)
            .unwrap();
        engine.stop(&mut out).unwrap();
        assert_eq!(
            events,
            vec![
                (Key::KeyR, true),
                (Key::KeyR, false),
                (Key::KeyR, true),
                (Key::KeyR, false)
            ]
        );
    }
    #[test]
    fn failed_repeat_release_is_retried_by_stop() {
        let start = Instant::now();
        let mut binding = repeat_binding();
        binding.repeats.truncate(1);
        let mut engine = Engine::new(vec![binding], start);
        let mut events = vec![];
        engine
            .button(Button::Left, true, start, &mut |_, _| Ok(()))
            .unwrap();
        engine
            .tick(start, &mut |key, down| {
                events.push((key, down));
                Ok(())
            })
            .unwrap();
        assert!(engine
            .stop(&mut |_, _| Err("release failed".into()))
            .is_err());
        engine
            .stop(&mut |key, down| {
                events.push((key, down));
                Ok(())
            })
            .unwrap();
        engine
            .tick(start + Duration::from_secs(8), &mut |_, _| {
                panic!("Stopped repeats must stay cancelled")
            })
            .unwrap();
        assert_eq!(events, vec![(Key::KeyR, true), (Key::KeyR, false)]);
    }
}
