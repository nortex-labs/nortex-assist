//! What the voice assistant is doing right now, told in one place from the facts, and the rules
//! that hold whatever happens: the mascot is on the screen only while it hears or works a phrase
//! out, a recording ends even if the key's release got lost, nothing hangs for ever, and a phrase
//! never disappears without a word. Pure logic: the app gathers the facts (`App::facts`) and does
//! what is decided here (`App::guard_tick`).

use std::time::Duration;

/// Recognition that takes longer has hung (or the internet has): said so, the next phrase is free.
pub const RECOGNISE_MAX: Duration = Duration::from_secs(15);
/// A dictation into the chat may be a minute long.
pub const DICTATION_MAX: Duration = Duration::from_secs(50);
/// An answer of the AI: it says itself what went wrong before that, if it can.
pub const THINK_MAX: Duration = Duration::from_secs(100);
/// The key is up by Windows' word, but its release never came: after that the recording ends.
pub const KEY_LOST: Duration = Duration::from_millis(350);
/// Shorter sounds are clicks and coughs: the mascot does not jump out for them.
pub const SPEECH_MS: u32 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// nothing is going on, and the assistant hears only its key
    Idle,
    /// the listening is on, nobody speaks to it
    Waiting,
    /// a phrase is being said to it
    Hearing,
    /// the sound is being turned into words
    Recognising,
    /// thinking or doing
    Working,
    /// the result is on the screen
    Showing,
}

/// Everything `Phase` and the rules depend on.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts {
    /// recording with the key held (or the microphone button): for how long
    pub recording: Option<Duration>,
    /// it goes on only while the key is held
    pub by_key: bool,
    /// the key is not held any more, by Windows' word: since when
    pub key_up: Option<Duration>,
    /// the words are being worked out: for how long
    pub recognising: Option<Duration>,
    /// a dictation into the chat window, not a command
    pub dictation: bool,
    /// the card says "Думаю…" or a step is being done: for how long nothing new was heard of it
    pub working: Option<Duration>,
    /// a task that takes minutes by its nature (Claude Code in the background, a test being solved)
    pub long_work: bool,
    pub ear_on: bool,
    /// the name was said, the request is awaited
    pub named: bool,
    /// a phrase counts without the name now: open listening, or right after an action
    pub open: bool,
    /// the speakers play something: the microphone hears that, not the user
    pub playing: bool,
    /// how much voice there is in the phrase being heard
    pub speech_ms: u32,
    /// the card, a drawing or the numbers are on the screen
    pub shown: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// the key was let go, but nobody told: finish the recording as if they did
    KeyLost,
    RecogniseStuck,
    ThinkStuck,
}

impl Facts {
    /// Somebody really speaks to the assistant without the key.
    fn spoken_to(&self) -> bool {
        self.ear_on && (self.named || (self.open && !self.playing && self.speech_ms >= SPEECH_MS))
    }

    pub fn phase(&self) -> Phase {
        if self.recording.is_some() {
            Phase::Hearing
        } else if self.recognising.is_some() {
            Phase::Recognising
        } else if self.spoken_to() {
            Phase::Hearing
        } else if self.working.is_some() {
            Phase::Working
        } else if self.shown {
            Phase::Showing
        } else if self.ear_on {
            Phase::Waiting
        } else {
            Phase::Idle
        }
    }

    /// The mascot by the pointer: 2 hears, 3 works the words out; None: it is not there at all.
    pub fn mascot(&self) -> Option<i32> {
        match self.phase() {
            Phase::Hearing if self.dictation => None,
            Phase::Recognising if self.dictation => None,
            Phase::Hearing => Some(2),
            Phase::Recognising => Some(3),
            _ => None,
        }
    }

    pub fn trouble(&self) -> Option<Trouble> {
        if self.recording.is_some() {
            return (self.by_key && self.key_up.is_some_and(|t| t >= KEY_LOST)).then_some(Trouble::KeyLost);
        }
        if let Some(t) = self.recognising {
            return (t >= if self.dictation { DICTATION_MAX } else { RECOGNISE_MAX }).then_some(Trouble::RecogniseStuck);
        }
        (!self.long_work && self.working.is_some_and(|t| t >= THINK_MAX)).then_some(Trouble::ThinkStuck)
    }

    /// Nothing is going on and nothing is shown: the guard may rest.
    pub fn quiet(&self) -> bool {
        matches!(self.phase(), Phase::Idle | Phase::Waiting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(n: u64) -> Option<Duration> {
        Some(Duration::from_secs(n))
    }

    #[test]
    fn a_video_does_not_keep_the_mascot() {
        // open listening, a video talks for a minute: the mascot used to stick to the pointer
        let f = Facts { ear_on: true, open: true, playing: true, speech_ms: 60_000, ..Default::default() };
        assert_eq!(f.mascot(), None);
        assert_eq!(f.phase(), Phase::Waiting);
        // the same voice with the speakers silent is the user
        assert_eq!(Facts { playing: false, ..f }.mascot(), Some(2));
        // the name said over the music
        assert_eq!(Facts { named: true, ..f }.mascot(), Some(2));
    }

    #[test]
    fn the_time_after_an_action_is_not_hearing() {
        // for 25–60 s after an action a phrase counts without the name: only a voice brings it out
        let f = Facts { ear_on: true, open: true, ..Default::default() };
        assert_eq!(f.mascot(), None);
        assert_eq!(Facts { speech_ms: 100, ..f }.mascot(), None);
        assert_eq!(Facts { speech_ms: 400, ..f }.mascot(), Some(2));
    }

    #[test]
    fn a_lost_release_ends_the_recording() {
        let f = Facts { recording: s(2), by_key: true, ..Default::default() };
        assert_eq!(f.trouble(), None);
        assert_eq!(Facts { key_up: Some(Duration::from_millis(100)), ..f }.trouble(), None);
        assert_eq!(Facts { key_up: Some(Duration::from_millis(400)), ..f }.trouble(), Some(Trouble::KeyLost));
        // the microphone button in the window: no key to hold
        assert_eq!(Facts { by_key: false, key_up: s(9), ..f }.trouble(), None);
    }

    #[test]
    fn nothing_hangs_for_ever() {
        assert_eq!(Facts { recognising: s(5), ..Default::default() }.trouble(), None);
        assert_eq!(Facts { recognising: s(15), ..Default::default() }.trouble(), Some(Trouble::RecogniseStuck));
        assert_eq!(Facts { recognising: s(15), dictation: true, ..Default::default() }.trouble(), None);
        assert_eq!(Facts { working: s(99), ..Default::default() }.trouble(), None);
        assert_eq!(Facts { working: s(100), ..Default::default() }.trouble(), Some(Trouble::ThinkStuck));
        assert_eq!(Facts { working: s(900), long_work: true, ..Default::default() }.trouble(), None);
    }

    #[test]
    fn the_guard_rests_only_when_nothing_is_on() {
        assert!(Facts::default().quiet());
        assert!(Facts { ear_on: true, ..Default::default() }.quiet());
        assert!(!Facts { shown: true, ..Default::default() }.quiet());
        assert!(!Facts { working: s(1), ..Default::default() }.quiet());
    }
}
