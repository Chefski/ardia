use ardia_engine::Services;
use ardia_ui::site::model::ContentBlockerCommand;
use serde_json::{Map, Value, json};

use super::kit::{
    EngineTarget, bad, didnt, engine_failed, engine_target, failed, later, refused, shown,
};
use super::old;
use super::table::{Done, Run, SocketMethod};
use crate::coordinator::AppCoordinator;
use crate::ipc::ControlError;

const NOT_HERE_YET: &str = "This Ardia can't change the ad blocker's trusted sites from the ardia command yet; turn off Block Ads & Trackers in Site Controls for the site instead.";

fn origin_of(value: Option<&Value>) -> Result<String, ControlError> {
    let text = value.and_then(Value::as_str).unwrap_or_default();
    let origin = url::Url::parse(text)
        .ok()
        .map(|u| u.origin().ascii_serialization())
        .filter(|o| o != "null");
    match origin {
        Some(origin) if origin == text => Ok(origin),
        _ => Err(bad(format!(
            "{} isn't an origin like https://example.com.",
            shown(value)
        ))),
    }
}

fn is_host_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 63
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !label.starts_with('-')
        && !label.ends_with('-')
}

fn site_of(value: Option<&Value>) -> Result<String, ControlError> {
    let site = value
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let shaped = (1..=253).contains(&site.len()) && site.split('.').all(is_host_label);
    if !shaped || (!site.contains('.') && site != "localhost") {
        return Err(bad(format!(
            "{} isn't a site like example.com (a host name, no scheme, port or path).",
            shown(value)
        )));
    }
    Ok(site)
}

fn settings_of(reply: Value) -> Value {
    match reply.get("settings") {
        Some(settings) if settings.is_object() => settings.clone(),
        _ if reply.get("settings").is_some() => json!({}),
        _ => reply,
    }
}

fn zoom_factors(reply: &Value) -> Value {
    let levels = reply.get("levels").unwrap_or(reply);
    Value::Object(
        levels
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(host, level)| {
                let factor = crate::page_zoom::ZOOM_FACTOR_BASE.powf(level.as_f64()?);
                Some((
                    host.clone(),
                    ardia_state::json::js_number((factor * 1e6).round() / 1e6),
                ))
            })
            .collect::<Map<String, Value>>(),
    )
}

fn with_target(c: &AppCoordinator, p: &Value, done: Done) -> Option<(EngineTarget, Done)> {
    match engine_target(c, p) {
        Ok(target) => Some((target, done)),
        Err(e) => {
            done(Err(e));
            None
        }
    }
}

fn origins(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    let Some((t, done)) = with_target(c, &p, done) else {
        return;
    };
    let reply = Services::new(t.engine.as_ref(), &t.dir).sites().origins();
    later(c, done, async move {
        let reply = reply.await.map_err(engine_failed)?;
        Ok(reply.get("origins").cloned().unwrap_or(reply))
    });
}

fn get(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    let origin = match origin_of(p.get("origin")) {
        Ok(origin) => origin,
        Err(e) => return done(Err(e)),
    };
    let Some((t, done)) = with_target(c, &p, done) else {
        return;
    };
    let reply = Services::new(t.engine.as_ref(), &t.dir)
        .sites()
        .settings(&origin);
    later(c, done, async move {
        Ok(settings_of(reply.await.map_err(engine_failed)?))
    });
}

fn set(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    let origin = match origin_of(p.get("origin")) {
        Ok(origin) => origin,
        Err(e) => return done(Err(e)),
    };
    let Some((t, done)) = with_target(c, &p, done) else {
        return;
    };
    let kind = p["type"].as_str().unwrap_or_default().to_owned();
    let value = p["value"].as_str().unwrap_or_default().to_owned();
    let write = Services::new(t.engine.as_ref(), &t.dir)
        .sites()
        .set_setting(&origin, &kind, &value);
    let engine = t.engine.clone();
    let dir = t.dir.clone();
    later(c, done, async move {
        write.await.map_err(engine_failed)?;
        let after = settings_of(
            Services::new(engine.as_ref(), &dir)
                .sites()
                .settings(&origin)
                .await
                .map_err(engine_failed)?,
        );
        let row = &after[&kind];
        let took = if value == "default" {
            row["isDefault"] == true
        } else {
            row["value"] == value.as_str()
        };
        if !took {
            return Err(didnt(format!("{kind} didn't change for {origin}.")));
        }
        Ok(after)
    });
}

fn reset(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    let origin = match origin_of(p.get("origin")) {
        Ok(origin) => origin,
        Err(e) => return done(Err(e)),
    };
    let Some((t, done)) = with_target(c, &p, done) else {
        return;
    };
    let reply = Services::new(t.engine.as_ref(), &t.dir)
        .sites()
        .reset(&origin);
    later(c, done, async move {
        reply.await.map_err(engine_failed)?;
        Ok(json!({ "ok": true }))
    });
}

fn clear_data(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    let site = match site_of(p.get("site")) {
        Ok(site) => site,
        Err(e) => return done(Err(e)),
    };
    let Some((t, done)) = with_target(c, &p, done) else {
        return;
    };
    let carry_profile = c.store().snapshot().engine_profile(&t.profile);
    let reply = c.clear_one_site(t.engine, t.dir, carry_profile, format!("https://{site}"));
    later(c, done, async move {
        let cleared = reply
            .await
            .map_err(|_| failed("clear did not finish"))?
            .map_err(engine_failed)?;
        Ok(json!({
            "site": site,
            "cookies": cleared.get("cookies").cloned().unwrap_or(json!(false)),
            "storage": cleared.get("storage").cloned().unwrap_or(json!(false)),
        }))
    });
}

fn ad_blocker_now(c: &AppCoordinator) -> Result<(bool, Vec<String>), ControlError> {
    let Some(view) = c.content_blocker_view() else {
        return Err(failed(
            "Ardia couldn't read the ad blocker's state; try again in a moment.",
        ));
    };
    if !view.stats.ready && view.stats.error.is_some() {
        return Err(failed(
            "Ardia couldn't read the ad blocker's state; try again in a moment.",
        ));
    }
    let mut allowed = view.allowed_hosts.clone();
    allowed.sort();
    Ok((view.enabled, allowed))
}

fn blocker_row(enabled: bool, allowed: &[String]) -> Value {
    json!({ "enabled": enabled, "allowedSites": allowed })
}

fn ad_blocker(c: &AppCoordinator, _: u64, _: &Value) -> Result<Value, ControlError> {
    let (enabled, allowed) = ad_blocker_now(c)?;
    Ok(blocker_row(enabled, &allowed))
}

fn merged(base: Value, extra: Value) -> Value {
    let mut out = base;
    if let (Some(out), Some(extra)) = (out.as_object_mut(), extra.as_object()) {
        for (k, v) in extra {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

fn allow_ads(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    let site = match site_of(p.get("site")) {
        Ok(site) => site,
        Err(e) => return done(Err(e)),
    };
    let Some((t, done)) = with_target(c, &json!({}), done) else {
        return;
    };
    let probe = format!("ardia-probe.{site}");
    let check = Services::new(t.engine.as_ref(), &t.dir)
        .sites()
        .registrable_domains(&[site.clone(), probe]);
    let weak = c.weak();
    later(c, done, async move {
        let reply = check.await.map_err(|e| {
            if e.to_string().contains("unknown") {
                refused(NOT_HERE_YET)
            } else {
                failed("Ardia couldn't check whether that's one site; try again.")
            }
        })?;
        let domains: Vec<Option<String>> = reply
            .get("domains")
            .and_then(Value::as_array)
            .map(|d| d.iter().map(|x| x.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        let registrable = match domains.as_slice() {
            [Some(a), Some(b)] if a == b => Some(a.clone()),
            _ => None,
        };
        let one_site = registrable
            .as_ref()
            .is_some_and(|r| site == *r || site.ends_with(&format!(".{r}")));
        if !one_site {
            return Err(bad(format!(
                "{site} isn't one site: it's a public suffix or an IP address, so trusting it would cover sites run by others. Give the site itself, like example.com or app.example.com."
            )));
        }
        let c = weak
            .upgrade()
            .ok_or_else(|| failed(crate::ipc::LEFT_BEFORE_ANSWER))?;
        let (enabled, mut allowed) = ad_blocker_now(&c)?;
        let _write = crate::request_ticket::admit_write()?;
        let written = c.content_blocker_command(ContentBlockerCommand::SetAllowed {
            host: site.clone(),
            allowed: true,
        });
        match written.await {
            Ok(Ok(_)) => {}
            Ok(Err(problem)) => return Err(failed(problem)),
            Err(_) => return Err(failed(crate::ipc::LEFT_BEFORE_ANSWER)),
        }
        if !allowed.contains(&site) {
            allowed.push(site.clone());
            allowed.sort();
        }
        Ok(merged(
            json!({ "site": site, "trusted": true, "covers": format!("{site} and its subdomains") }),
            blocker_row(enabled, &allowed),
        ))
    });
}

fn block_ads(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    let site = match site_of(p.get("site")) {
        Ok(site) => site,
        Err(e) => return done(Err(e)),
    };
    let (enabled, before) = match ad_blocker_now(c) {
        Ok(state) => state,
        Err(e) => return done(Err(e)),
    };
    if !before.contains(&site) {
        let broader = before.iter().find(|e| site.ends_with(&format!(".{e}")));
        return done(Err(refused(match broader {
            Some(b) => format!(
                "{site} isn't in the trusted list itself; {b} is, and covers it. Block ads on {b} to take that entry out."
            ),
            None => format!("{site} isn't in the ad blocker's trusted list."),
        })));
    }
    let written = c.content_blocker_command(ContentBlockerCommand::RemoveAllowed(site.clone()));
    later(c, done, async move {
        match written.await {
            Ok(Ok(_)) => {}
            Ok(Err(problem)) => return Err(failed(problem)),
            Err(_) => return Err(failed(crate::ipc::LEFT_BEFORE_ANSWER)),
        }
        let after: Vec<String> = before.into_iter().filter(|e| *e != site).collect();
        let covered = after
            .iter()
            .find(|e| site.ends_with(&format!(".{e}")))
            .cloned();
        let mut out = json!({ "site": site, "removed": true, "trusted": covered.is_some() });
        if let Some(covered) = covered {
            out["coveredBy"] = json!(covered);
        }
        Ok(merged(out, blocker_row(enabled, &after)))
    });
}

fn zoom_levels(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    let Some((t, done)) = with_target(c, &p, done) else {
        return;
    };
    let reply = Services::new(t.engine.as_ref(), &t.dir)
        .sites()
        .zoom_levels();
    later(c, done, async move {
        Ok(zoom_factors(&reply.await.map_err(engine_failed)?))
    });
}

fn host_shaped(host: &str) -> bool {
    let (name, port) = host.split_once(':').unwrap_or((host, ""));
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        && (host.find(':').is_none()
            || (!port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())))
}

fn set_zoom(c: &AppCoordinator, _: u64, p: Value, done: Done) {
    let host = p["host"].as_str().unwrap_or_default().to_owned();
    if !host_shaped(&host) {
        return done(Err(bad("host is a host name like example.com.")));
    }
    let Some((t, done)) = with_target(c, &p, done) else {
        return;
    };
    let zoom = p["zoom"].as_f64().unwrap_or(1.0);
    let level = crate::page_zoom::zoom_level(zoom);
    let write = Services::new(t.engine.as_ref(), &t.dir)
        .sites()
        .set_zoom(&host, level);
    let engine = t.engine.clone();
    let dir = t.dir.clone();
    later(c, done, async move {
        write.await.map_err(engine_failed)?;
        let reply = Services::new(engine.as_ref(), &dir)
            .sites()
            .zoom_levels()
            .await
            .map_err(engine_failed)?;
        Ok(zoom_factors(&reply))
    });
}
pub const METHODS: &[SocketMethod] = &[
    SocketMethod {
        name: "sites.origins",
        mutates: false,
        description: "Origins with their own site settings",
        params: || old::params("sites.origins"),
        result: "[origin]",
        run: Run::Later(origins),
        wait: None,
    },
    SocketMethod {
        name: "sites.get",
        mutates: false,
        description: "An origin's settings and permissions: camera, location, notifications, pop-ups, JavaScript, sound, …",
        params: || old::params("sites.get"),
        result: "{type: {value, isDefault}}",
        run: Run::Later(get),
        wait: None,
    },
    SocketMethod {
        name: "sites.set",
        mutates: true,
        description: "Allow, block or ask for one permission on an origin, or put it back to the default",
        params: || old::params("sites.set"),
        result: "{type: {value, isDefault}}",
        run: Run::Later(set),
        wait: None,
    },
    SocketMethod {
        name: "sites.reset",
        mutates: true,
        description: "Put every setting of an origin back to the default",
        params: || old::params("sites.reset"),
        result: "{ok}",
        run: Run::Later(reset),
        wait: None,
    },
    SocketMethod {
        name: "sites.clearData",
        mutates: true,
        description: "Delete a whole site's cookies and stored data: its registrable domain and every subdomain, over http and https (mail.example.com clears all of example.com)",
        params: || old::params("sites.clearData"),
        result: "{site, cookies, storage}",
        run: Run::Later(clear_data),
        wait: None,
    },
    SocketMethod {
        name: "sites.adBlocker",
        mutates: false,
        description: "The built-in ad blocker (uBlock Origin): whether it's on and the sites it lets through",
        params: || old::params("sites.adBlocker"),
        result: "{enabled, allowedSites}",
        run: Run::Now(ad_blocker),
        wait: None,
    },
    SocketMethod {
        name: "sites.allowAds",
        mutates: true,
        description: "Add a site to the built-in ad blocker's trusted list, as turning off Block Ads & Trackers in Site Controls does: it covers the site's subdomains, in every profile, from the next page load. A public suffix or IP address is refused",
        params: || old::params("sites.allowAds"),
        result: "{site, trusted, covers, enabled, allowedSites}",
        run: Run::Later(allow_ads),
        wait: None,
    },
    SocketMethod {
        name: "sites.blockAds",
        mutates: true,
        description: "Take a site out of the built-in ad blocker's trusted list. Only that entry goes: an entry sites.adBlocker lists, never a broader one or one uBlock ships with. trusted says whether a broader entry (coveredBy) still lets the site through",
        params: || old::params("sites.blockAds"),
        result: "{site, removed, trusted, coveredBy?, enabled, allowedSites}",
        run: Run::Later(block_ads),
        wait: None,
    },
    SocketMethod {
        name: "sites.zoomLevels",
        mutates: false,
        description: "Zoom per host",
        params: || old::params("sites.zoomLevels"),
        result: "{host: zoom}",
        run: Run::Later(zoom_levels),
        wait: None,
    },
    SocketMethod {
        name: "sites.setZoom",
        mutates: true,
        description: "Set a host's zoom (1 is 100%)",
        params: || old::params("sites.setZoom"),
        result: "{host: zoom}",
        run: Run::Later(set_zoom),
        wait: None,
    },
];
