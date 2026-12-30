use super::*;

pub(super) fn apply(state: &mut AppState, action: Msg) -> Vec<Effect> {
    let mut fx = Vec::new();
    let same = match action {
        Msg::GatewayCut(cut) => {
            if state.gateway.cut == cut {
                true
            } else {
                state.gateway.cut = cut;
                state.gateway.usage = Report::Reading;
                fx.push(Effect::LoadGatewayUsage(cut));
                false
            }
        }
        Msg::GatewayHealthLoaded(res) => settled(&mut state.gateway.health, HealthReport::same_picture, res),
        Msg::GatewayUsageLoaded(cut, res) => {
            if cut == state.gateway.cut {
                settled(&mut state.gateway.usage, UsageReport::same_picture, res)
            } else {
                true
            }
        }
        Msg::GatewayLatencyLoaded(res) => settled(&mut state.gateway.latency, LatencyReport::same_picture, res),
        _ => false,
    };
    if same {
        state.unchanged = true;
    }
    fx
}

fn settled<T>(held: &mut Report<T>, same: fn(&T, &T) -> bool, res: Result<T, ApiError>) -> bool {
    match res {
        Ok(report) => {
            let same = held.read().is_some_and(|old| same(old, &report));
            *held = Report::Read(report);
            same
        }
        Err(e) => {
            let words = plain_error(&e);
            let same = held.failed() == Some(words.as_str());
            *held = Report::Failed(words);
            same
        }
    }
}

pub(super) fn ask_when_open(state: &mut AppState) -> Vec<Effect> {
    if !state.gateway_section_open() {
        return Vec::new();
    }
    state.gateway.asking();
    vec![Effect::LoadGatewayHealth, Effect::LoadGatewayUsage(state.gateway.cut), Effect::LoadGatewayLatency]
}
