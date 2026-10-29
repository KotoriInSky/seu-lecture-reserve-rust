use crate::api::Listing;
use crate::domain::Lecture;
use anyhow::Result;
use chrono::{DateTime, FixedOffset};
use serde_json::{Value, json};

pub fn print_json(value: &Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn lecture_json(l: &Lecture) -> Value {
    json!({
        "id": l.id,
        "title": l.title,
        "category": l.category,
        "campus": l.campus,
        "location": l.location,
        "start": l.start.to_rfc3339(),
        "end": l.end.to_rfc3339(),
        "online": l.online,
        "reservable": l.reservable,
    })
}

/// `list --json` document; see `docs/CLI_SPEC.md` §3.6.
pub fn listing_json(
    listing: &Listing,
    shown: &[Lecture],
    bookings: &[Lecture],
    generated_at: DateTime<FixedOffset>,
) -> Value {
    let lectures: Vec<_> = shown
        .iter()
        .map(|l| {
            let mut v = lecture_json(l);
            if let Some(s) = listing.states.get(&l.id) {
                v["status_code"] = json!(s.availability);
                v["status_text"] = json!(s.availability.label());
                v["seats"] = json!({"booked": s.booked, "total": s.total});
                v["opens_at"] = json!(s.opens_at.map(|t| t.to_rfc3339()));
                v["closes_at"] = json!(s.closes_at.map(|t| t.to_rfc3339()));
            }
            v
        })
        .collect();
    json!({
        "generated_at": generated_at.to_rfc3339(),
        "server_time": listing.server_time.to_rfc3339(),
        "lectures": lectures,
        "bookings": bookings.iter().map(lecture_json).collect::<Vec<_>>(),
    })
}

pub fn print_lectures(listing: &Listing, shown: &[Lecture]) {
    for (i, l) in shown.iter().enumerate() {
        println!(
            "{}. {}\n   {} | {}–{} | {}\n   {}",
            i + 1,
            l.title,
            l.category,
            l.start.format("%m-%d %H:%M"),
            l.end.format("%H:%M"),
            l.location,
            listing
                .statuses
                .get(&l.id)
                .map(String::as_str)
                .unwrap_or("未知")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::parse_listing;

    #[test]
    fn listing_json_has_machine_and_human_status() {
        let listing = parse_listing(&json!({"code":0,"datas":{
            "xtdqsj":"2026-10-26 18:59:00","hdlbList":[{
                "WID":"sample","JZMC":"【线上】示例讲座","JZXL_DISPLAY":"其他","JZDD":"腾讯会议",
                "SZXQ_DISPLAY":"九龙湖校区","FBZT":"1",
                "JZSJ":"2026-10-27 18:30:00","HDJSSJ":"2026-10-27 20:30:00",
                "YYKSSJ":"2026-10-26 19:00:00","YYJSSJ":"2026-10-27 12:00:00","HDZRS":"150"}],
            "hdrsList":[],"xsxxList":[]}}))
        .unwrap();
        let now = listing.server_time;
        let v = listing_json(&listing, &listing.lectures, &[], now);
        assert_eq!(
            v,
            json!({
                "generated_at": "2026-10-26T18:59:00+08:00",
                "server_time": "2026-10-26T18:59:00+08:00",
                "lectures": [{
                    "id": "sample",
                    "title": "【线上】示例讲座",
                    "category": "其他",
                    "campus": "九龙湖校区",
                    "location": "腾讯会议",
                    "start": "2026-10-27T18:30:00+08:00",
                    "end": "2026-10-27T20:30:00+08:00",
                    "online": true,
                    "reservable": false,
                    "status_code": "not_open",
                    "status_text": "未开放",
                    "seats": {"booked": 0, "total": 150},
                    "opens_at": "2026-10-26T19:00:00+08:00",
                    "closes_at": "2026-10-27T12:00:00+08:00"
                }],
                "bookings": []
            })
        );
    }
}
