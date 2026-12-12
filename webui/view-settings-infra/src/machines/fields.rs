use gatehouse_webui_api::{
    Machine, enforcement_scope_label, execution_mechanism_label, harness_identity_label,
    runtime_backend_label, runtime_placement_label,
};

pub(super) fn machine_list_subtitle(machine: &Machine) -> String {
    let mut parts = Vec::with_capacity(4);
    if let Some(placement) = machine
        .runtime_report
        .as_ref()
        .and_then(|report| report.placement)
    {
        parts.push(runtime_placement_label(placement).to_owned());
    }
    if let Some(backend) = machine.runtime_backend {
        parts.push(format!("{} runtime", runtime_backend_label(backend)));
    }
    parts.push(format!("Capacity {}", machine.capacity));
    parts.push(if machine.is_revoked {
        "Revoked".to_owned()
    } else if machine.is_draining {
        "Draining".to_owned()
    } else {
        heartbeat(machine.last_heartbeat)
    });
    parts.join(" · ")
}

pub(super) fn machine_detail_fields(
    id: &str,
    machine: &Machine,
    profile: String,
) -> Vec<(String, String)> {
    machine_detail_fields_at(id, machine, profile, js_sys::Date::now() / 1000.0)
}

pub(crate) fn machine_detail_fields_at(
    id: &str,
    machine: &Machine,
    profile: String,
    now_secs: f64,
) -> Vec<(String, String)> {
    let status = if machine.is_revoked {
        "Revoked".to_owned()
    } else if machine.is_draining {
        "Draining".to_owned()
    } else {
        heartbeat_at(machine.last_heartbeat, now_secs)
    };
    let mut fields = vec![
        ("ID".to_owned(), id.to_owned()),
        ("Profile".to_owned(), profile),
        (
            "Session runtime".to_owned(),
            machine
                .runtime_backend
                .map_or("Unreported", runtime_backend_label)
                .to_owned(),
        ),
    ];
    if let Some(report) = &machine.runtime_report {
        if let Some(placement) = report.placement {
            fields.push((
                "Placement".to_owned(),
                runtime_placement_label(placement).to_owned(),
            ));
        }
        if let Some(mechanism) = report.mechanism {
            fields.push((
                "Mechanism".to_owned(),
                execution_mechanism_label(mechanism).to_owned(),
            ));
        }
        if let Some(identity) = report.identity_mode {
            fields.push((
                "Identity".to_owned(),
                harness_identity_label(identity).to_owned(),
            ));
        }
        if let Some(scope) = report.enforcement_scope {
            fields.push((
                "Enforcement".to_owned(),
                enforcement_scope_label(scope).to_owned(),
            ));
        }
    }
    fields.push(("Session capacity".to_owned(), machine.capacity.to_string()));
    fields.push(("Status".to_owned(), status));
    fields
}

fn heartbeat(value: u64) -> String {
    heartbeat_at(value, js_sys::Date::now() / 1000.0)
}

fn heartbeat_at(value: u64, now_secs: f64) -> String {
    if value == 0 {
        return "Awaiting first heartbeat".to_owned();
    }
    let Ok(seconds) = u32::try_from(value) else {
        return "Heartbeat time unavailable".to_owned();
    };
    let age = (now_secs - f64::from(seconds)).max(0.0);
    if age < 60.0 {
        "Heartbeat within the last minute".to_owned()
    } else {
        format!("Last heartbeat {:.0} minutes ago", age / 60.0)
    }
}
