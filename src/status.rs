use crate::words::t;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status {
    Pass,
    Fail,
    Warn,
    Running,
    NotRun,
}

pub(crate) fn console() -> bool {
    std::env::var("TERM").is_ok_and(|term| term == "linux")
}

impl Status {
    pub fn square(self) -> &'static str {
        match (self, console()) {
            (Status::Pass, false) => "■",
            (Status::Fail, false) => "▨",
            (Status::Warn, false) => "▧",
            (Status::Running, false) => "▩",
            (Status::NotRun, false) => "□",
            (Status::Pass, true) => "█",
            (Status::Fail, true) => "▓",
            (Status::Warn | Status::Running, true) => "▒",
            (Status::NotRun, true) => "░",
        }
    }

    pub fn caps(self) -> String {
        match self {
            Status::Pass => t("Pass", &[]).to_uppercase(),
            Status::Fail => t("Fail", &[]).to_uppercase(),
            Status::Warn => t("Warn", &[]).to_uppercase(),
            Status::Running => String::from("..."),
            Status::NotRun => String::from("--"),
        }
    }

    pub fn word(self) -> String {
        match self {
            Status::Running => t("Running", &[]).to_uppercase(),
            Status::NotRun => t("Not yet", &[]).to_uppercase(),
            _ => self.caps(),
        }
    }

    pub fn from_caps(word: &str) -> Option<Status> {
        match word {
            "PASS" => Some(Status::Pass),
            "FAIL" => Some(Status::Fail),
            "WARN" => Some(Status::Warn),
            "SKIP" | "NOT YET" | "--" => Some(Status::NotRun),
            _ => None,
        }
    }
}
