//! Short-lived context for one selected Go model. Never serialized to disk.
use super::*;

#[derive(Default)]
pub(super) struct Context(VecDeque<(Instant, Value)>);

impl Context {
    fn expire(&mut self, now: Instant) {
        self.0
            .retain(|(at, _)| now.saturating_duration_since(*at) < Duration::from_secs(300));
    }

    pub(super) fn recent(&mut self, now: Instant) -> Vec<Value> {
        self.expire(now);
        self.0.iter().map(|(_, turn)| turn.clone()).collect()
    }

    pub(super) fn remember(&mut self, now: Instant, text: &str, reply: &str) {
        self.expire(now);
        if self.0.len() == 5 {
            self.0.pop_front();
        }
        let excerpt = |s: &str| s.chars().take(384).collect::<String>();
        self.0.push_back((
            now,
            json!({"user":excerpt(text),"assistant":excerpt(reply)}),
        ));
    }
}

pub(super) static HISTORY: Mutex<Context> = Mutex::new(Context(VecDeque::new()));

pub(super) fn clear() {
    *HISTORY.lock().unwrap_or_else(|e| e.into_inner()) = Context::default();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_history_expires_each_turn() {
        let mut history = Context::default();
        let start = Instant::now();
        for i in 0..6 {
            history.remember(
                start + Duration::from_secs(i),
                &i.to_string(),
                &"好".repeat(800),
            );
        }
        let recent = history.recent(start + Duration::from_secs(300));
        assert_eq!(recent.len(), 5);
        assert_eq!(recent[0]["user"], "1");
        assert_eq!(
            recent[4]["assistant"].as_str().unwrap().chars().count(),
            384
        );
        let mut keys: Vec<_> = recent[0].as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["assistant", "user"]);
        assert_eq!(history.recent(start + Duration::from_secs(301)).len(), 4);
        assert!(history.recent(start + Duration::from_secs(305)).is_empty());
    }
}
