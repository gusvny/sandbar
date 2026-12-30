#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    Unknown,
    Ok,
    Unreachable(String),
    Degraded(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthState {
    pub health: Health,
    pub raw: String,
    pub checking: bool,
    pub show_details: bool,
}

impl Default for HealthState {
    fn default() -> Self {
        HealthState { health: Health::Unknown, raw: String::new(), checking: false, show_details: false }
    }
}
