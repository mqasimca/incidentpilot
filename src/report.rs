use crate::{Report, Signal};
use std::fmt::Write;

fn label(signal: &Signal) -> String {
    match signal {
        Signal::Http5xxPercent(p) => format!("HTTP 5xx · {p}%"),
        Signal::PoolUsedPercent(p) => format!("Pool usage · {p}%"),
        Signal::PoolTimeout => "Connection checkout timed out".into(),
        Signal::Deployment => "Deployment started".into(),
        Signal::CrashLoop => "Pod entered CrashLoopBackOff".into(),
    }
}

fn status(r: &Report) -> &'static str {
    match r.hypotheses.len() {
        0 => "Insufficient evidence",
        1 => "One hypothesis to investigate",
        _ => "Competing hypotheses",
    }
}

fn review(r: &Report) -> String {
    match &r.review {
        None => "Rule-based analysis".to_string(),
        Some(v) if v.choice == "abstain" => "Local model abstained".to_string(),
        Some(v) => format!("Local model priority · {}", v.choice),
    }
}

pub fn text(r: &Report) -> String {
    let mut s = format!("{} — {}\n{}\n", r.service, status(r), review(r));
    for e in &r.timeline {
        let _ = writeln!(s, "{:+5}s  [{}] {}", e.seconds, e.id, label(&e.signal));
    }
    for f in &r.hypotheses {
        let _ = writeln!(
            s,
            "\n{} [{}]\n{}",
            f.title,
            f.evidence.join(", "),
            f.next_check
        );
    }
    s.push_str("\nRead only. Verify findings before taking action.");
    s
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub fn html(r: &Report) -> String {
    let mut s = include_str!("header.html").to_owned();
    let _ = write!(
        s,
        "<main><p class=tag>Service / {}</p><h1>{}</h1><p>{} · {} events in scope · {} from other services excluded</p><div class=grid><section><h2>Investigation</h2>",
        escape(&r.service),
        status(r),
        escape(&review(r)),
        r.timeline.len(),
        r.excluded_other_services
    );
    if r.hypotheses.is_empty() {
        s.push_str("<p>Check the error rate and collect deployment, pod and connection pool signals for the five minutes before the first breach.</p>");
    }
    for f in &r.hypotheses {
        let _ = write!(
            s,
            "<article><small>{}</small><h3>{}</h3>",
            escape(f.key),
            escape(f.title)
        );
        for id in &f.evidence {
            let _ = write!(s, "<a href=\"#ev-{}\">{}</a>", escape(id), escape(id));
        }
        let _ = write!(
            s,
            "<details open><summary>Next check</summary><p>{}</p></details></article>",
            escape(f.next_check)
        );
    }
    s.push_str("</section><section><h2>Event timeline</h2><p>Seconds relative to the snapshot reference time</p>");
    for e in &r.timeline {
        let hit = if Some(&e.id) == r.impact.as_ref() {
            " · first breach"
        } else {
            ""
        };
        let _ = write!(
            s,
            "<div class=row id=\"ev-{}\"><code>{:+}s</code><div>{}<br><small>{}{}</small></div></div>",
            escape(&e.id),
            e.seconds,
            label(&e.signal),
            escape(&e.id),
            hit
        );
    }
    s.push_str("</section></div><footer>Read only · Evidence links point to observations. Verify causality before taking action.</footer></main></html>");
    s
}
