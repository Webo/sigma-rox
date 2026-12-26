use crate::model::{sport_name, ActivityPoint, ActivitySummary, Route, RoutePoint, Waypoint};
use crate::time::format_utc;

/// Serialize a `Route` to a standard GPX 1.1 XML document.
pub fn to_gpx(route: &Route) -> String {
    let mut out = String::with_capacity(route.points.len() * 80 + 512);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<gpx version=\"1.1\" creator=\"sigma-rox\" xmlns=\"http://www.topografix.com/GPX/1/1\">\n");
    out.push_str("  <metadata>\n");
    out.push_str(&format!("    <name>{}</name>\n", escape_xml(&route.name)));
    if !route.description.is_empty() {
        out.push_str(&format!(
            "    <desc>{}</desc>\n",
            escape_xml(&route.description)
        ));
    }
    out.push_str("  </metadata>\n");

    for wp in &route.waypoints {
        out.push_str(&format!(
            "  <wpt lat=\"{:.6}\" lon=\"{:.6}\">\n",
            wp.lat, wp.lon
        ));
        if !wp.name.is_empty() {
            out.push_str(&format!("    <name>{}</name>\n", escape_xml(&wp.name)));
        }
        out.push_str("  </wpt>\n");
    }

    out.push_str("  <trk>\n");
    out.push_str(&format!("    <name>{}</name>\n", escape_xml(&route.name)));
    if !route.description.is_empty() {
        out.push_str(&format!(
            "    <desc>{}</desc>\n",
            escape_xml(&route.description)
        ));
    }
    out.push_str("    <trkseg>\n");
    for pt in &route.points {
        out.push_str(&format!(
            "      <trkpt lat=\"{:.6}\" lon=\"{:.6}\"><ele>{:.1}</ele></trkpt>\n",
            pt.lat, pt.lon, pt.altitude_m
        ));
    }
    out.push_str("    </trkseg>\n");
    out.push_str("  </trk>\n");
    out.push_str("</gpx>\n");
    out
}

/// Serialize a recorded activity to GPX 1.1, with sensor values in Garmin's widely supported
/// `TrackPointExtension`. `utc_offset_s` is the device clock's offset from UTC.
pub fn activity_to_gpx(
    summary: &ActivitySummary,
    segments: &[Vec<ActivityPoint>],
    utc_offset_s: i64,
) -> String {
    let utc = |clock_ms: i64| format_utc(clock_ms - utc_offset_s * 1000);
    let sport = escape_xml(&sport_name(summary.sport_id));
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(
        "<gpx version=\"1.1\" creator=\"sigma-rox\" xmlns=\"http://www.topografix.com/GPX/1/1\" \
         xmlns:gpxtpx=\"http://www.garmin.com/xmlschemas/TrackPointExtension/v1\">\n",
    );
    if let Some(first) = segments.iter().flatten().next() {
        out.push_str(&format!(
            "  <metadata>\n    <time>{}</time>\n  </metadata>\n",
            utc(first.clock_ms)
        ));
    }
    out.push_str(&format!(
        "  <trk>\n    <name>{} {}</name>\n    <type>{}</type>\n",
        sport, summary.start, sport
    ));
    for segment in segments {
        out.push_str("    <trkseg>\n");
        for p in segment {
            out.push_str(&format!(
                "      <trkpt lat=\"{:.6}\" lon=\"{:.6}\"><ele>{:.0}</ele><time>{}</time>\
                 <extensions><gpxtpx:TrackPointExtension><gpxtpx:atemp>{:.1}</gpxtpx:atemp>",
                p.lat,
                p.lon,
                p.altitude_m,
                utc(p.clock_ms),
                p.temperature_c
            ));
            if let Some(hr) = p.heart_rate {
                out.push_str(&format!("<gpxtpx:hr>{}</gpxtpx:hr>", hr));
            }
            if let Some(cad) = p.cadence {
                out.push_str(&format!("<gpxtpx:cad>{}</gpxtpx:cad>", cad));
            }
            out.push_str("</gpxtpx:TrackPointExtension></extensions></trkpt>\n");
        }
        out.push_str("    </trkseg>\n");
    }
    out.push_str("  </trk>\n</gpx>\n");
    out
}

/// Parse a GPX 1.0 / 1.1 document into a `Route`.
/// Supports `<trkpt>` tracks, `<rtept>` routes, and `<wpt>` waypoints.
pub fn from_gpx(xml: &str, fallback_name: &str) -> Result<Route, String> {
    let mut name = String::new();
    let mut description = String::new();
    let mut points = Vec::new();
    let mut waypoints = Vec::new();

    // Extract top-level track/route/metadata name & desc.
    for tag in ["trk", "rte", "metadata"] {
        if let Some(block) = find_first_element_body(xml, tag) {
            if name.is_empty() {
                if let Some(n) = extract_direct_child_text(block, "name") {
                    name = n;
                }
            }
            if description.is_empty() {
                if let Some(d) = extract_direct_child_text(block, "desc") {
                    description = d;
                }
            }
        }
    }
    if name.is_empty() {
        name = fallback_name.to_string();
    }

    // Parse <trkpt> elements first; fall back to <rtept> if no track points exist.
    parse_point_elements(xml, "trkpt", &mut points)?;
    if points.is_empty() {
        parse_point_elements(xml, "rtept", &mut points)?;
    }
    if points.is_empty() {
        return Err("GPX file contains no <trkpt> or <rtept> points".into());
    }

    // Parse <wpt> waypoints.
    parse_waypoints(xml, &mut waypoints)?;

    Ok(Route {
        id: String::new(),
        name,
        description,
        distance_m: 0.0,
        ascent_m: 0,
        descent_m: 0,
        rating: 0,
        guid: String::new(),
        modified_ms: 0,
        points,
        waypoints,
    })
}

fn parse_point_elements(xml: &str, tag: &str, out: &mut Vec<RoutePoint>) -> Result<(), String> {
    let open_pat = format!("<{}", tag);
    let close_pat = format!("</{}>", tag);
    let mut pos = 0;

    while let Some(rel) = xml[pos..].find(&open_pat) {
        let start = pos + rel;
        let after_name = start + open_pat.len();
        if let Some(next_ch) = xml.as_bytes().get(after_name) {
            if !next_ch.is_ascii_whitespace() && *next_ch != b'>' && *next_ch != b'/' {
                pos = after_name;
                continue;
            }
        }
        let Some(gt_rel) = xml[after_name..].find('>') else {
            break;
        };
        let gt = after_name + gt_rel;
        let attrs = &xml[after_name..gt];
        let self_closing = attrs.trim_end().ends_with('/');

        let lat = parse_attr_f64(attrs, "lat")
            .ok_or_else(|| format!("missing or invalid lat attribute in <{}>", tag))?;
        let lon = parse_attr_f64(attrs, "lon")
            .ok_or_else(|| format!("missing or invalid lon attribute in <{}>", tag))?;

        let mut altitude_m = 0.0;
        if self_closing {
            pos = gt + 1;
        } else if let Some(close_rel) = xml[gt + 1..].find(&close_pat) {
            let body = &xml[gt + 1..gt + 1 + close_rel];
            if let Some(ele_str) = find_first_element_body(body, "ele") {
                if let Ok(v) = ele_str.trim().parse::<f64>() {
                    altitude_m = v;
                }
            }
            pos = gt + 1 + close_rel + close_pat.len();
        } else {
            pos = gt + 1;
        }

        out.push(RoutePoint {
            lat,
            lon,
            altitude_m,
            waypoint_index: 0,
        });
    }
    Ok(())
}

fn parse_waypoints(xml: &str, out: &mut Vec<Waypoint>) -> Result<(), String> {
    let open_pat = "<wpt";
    let close_pat = "</wpt>";
    let mut pos = 0;

    while let Some(rel) = xml[pos..].find(open_pat) {
        let start = pos + rel;
        let after_name = start + open_pat.len();
        if let Some(next_ch) = xml.as_bytes().get(after_name) {
            if !next_ch.is_ascii_whitespace() && *next_ch != b'>' && *next_ch != b'/' {
                pos = after_name;
                continue;
            }
        }
        let Some(gt_rel) = xml[after_name..].find('>') else {
            break;
        };
        let gt = after_name + gt_rel;
        let attrs = &xml[after_name..gt];
        let self_closing = attrs.trim_end().ends_with('/');

        let lat = parse_attr_f64(attrs, "lat")
            .ok_or_else(|| "missing or invalid lat attribute in <wpt>".to_string())?;
        let lon = parse_attr_f64(attrs, "lon")
            .ok_or_else(|| "missing or invalid lon attribute in <wpt>".to_string())?;

        let mut name = String::new();
        if self_closing {
            pos = gt + 1;
        } else if let Some(close_rel) = xml[gt + 1..].find(close_pat) {
            let body = &xml[gt + 1..gt + 1 + close_rel];
            if let Some(n) = find_first_element_body(body, "name") {
                name = unescape_xml(n.trim());
            }
            pos = gt + 1 + close_rel + close_pat.len();
        } else {
            pos = gt + 1;
        }

        let idx = (out.len() + 1) as u16;
        out.push(Waypoint {
            lat,
            lon,
            name,
            category_id: 0,
            index: idx,
        });
    }
    Ok(())
}

fn parse_attr_f64(attrs: &str, name: &str) -> Option<f64> {
    let mut idx = 0;
    while let Some(rel) = attrs[idx..].find(name) {
        let pos = idx + rel;
        let before_ok = pos == 0 || attrs.as_bytes()[pos - 1].is_ascii_whitespace();
        let after = &attrs[pos + name.len()..];
        let trimmed = after.trim_start();
        if before_ok && trimmed.starts_with('=') {
            let val_part = trimmed[1..].trim_start();
            let quote = val_part.as_bytes().first().copied()?;
            if quote == b'"' || quote == b'\'' {
                let rest = &val_part[1..];
                let end = rest.find(quote as char)?;
                return rest[..end].trim().parse::<f64>().ok();
            }
        }
        idx = pos + name.len();
    }
    None
}

fn find_first_element_body<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{}", tag);
    let close = format!("</{}>", tag);
    let mut pos = 0;
    while let Some(rel) = xml[pos..].find(&open) {
        let start = pos + rel;
        let after = start + open.len();
        if let Some(b) = xml.as_bytes().get(after) {
            if !b.is_ascii_whitespace() && *b != b'>' && *b != b'/' {
                pos = after;
                continue;
            }
        }
        let gt = after + xml[after..].find('>')?;
        if xml[after..gt].trim_end().ends_with('/') {
            return Some("");
        }
        let body_start = gt + 1;
        let close_rel = xml[body_start..].find(&close)?;
        return Some(&xml[body_start..body_start + close_rel]);
    }
    None
}

fn extract_direct_child_text(parent_body: &str, tag: &str) -> Option<String> {
    // Only look before any <trkseg> or <trkpt> or <rtept> to avoid picking up point names.
    let cutoff = ["<trkseg", "<trkpt", "<rtept"]
        .iter()
        .filter_map(|m| parent_body.find(m))
        .min()
        .unwrap_or(parent_body.len());
    let head = &parent_body[..cutoff];
    let raw = find_first_element_body(head, tag)?.trim();
    if raw.is_empty() {
        return None;
    }
    // Strip CDATA wrapper if present.
    let stripped = if raw.starts_with("<![CDATA[") && raw.ends_with("]]>") {
        &raw[9..raw.len() - 3]
    } else {
        raw
    };
    Some(unescape_xml(stripped))
}

fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && c != '\n' && c != '\r' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_activity_gpx() {
        use crate::protocol::activity_codec::tests::{sample_header, sample_record};
        use crate::protocol::activity_codec::{decode_log_header, decode_log_records};
        let summary = decode_log_header(&sample_header(380), 1).unwrap();
        let mut segments = decode_log_records(&sample_record(72, 4), 72, &summary.start).unwrap();
        segments.push(segments[0].clone());
        let xml = activity_to_gpx(&summary, &segments, 7200);
        assert!(xml.contains("<name>Mountain bike 2024-05-01 10:15</name>"));
        assert!(xml.contains(
            "<trkpt lat=\"50.000000\" lon=\"-8.500000\"><ele>-3</ele>\
             <time>2024-05-01T08:15:25.100Z</time><extensions><gpxtpx:TrackPointExtension>\
             <gpxtpx:atemp>-2.5</gpxtpx:atemp><gpxtpx:hr>140</gpxtpx:hr>\
             </gpxtpx:TrackPointExtension></extensions></trkpt>"
        ));
        assert_eq!(xml.matches("<trkseg>").count(), 2);
        // The result can be uploaded again as a route.
        assert_eq!(from_gpx(&xml, "x").unwrap().points.len(), 2);
    }

    #[test]
    fn gpx_roundtrip() {
        let route = Route {
            id: "1".into(),
            name: "Alps & Valley <Test>".into(),
            description: "Morning ride".into(),
            distance_m: 1234.0,
            ascent_m: 120,
            descent_m: 80,
            rating: 4,
            guid: String::new(),
            modified_ms: 0,
            points: vec![
                RoutePoint { lat: 47.123456, lon: 11.654321, altitude_m: 620.0, waypoint_index: 1 },
                RoutePoint { lat: 47.124000, lon: 11.655000, altitude_m: 645.5, waypoint_index: 0 },
            ],
            waypoints: vec![Waypoint {
                lat: 47.123456,
                lon: 11.654321,
                name: "Start Cafe".into(),
                category_id: 0,
                index: 1,
            }],
        };

        let xml = to_gpx(&route);
        let parsed = from_gpx(&xml, "fallback").expect("valid gpx");
        assert_eq!(parsed.name, "Alps & Valley <Test>");
        assert_eq!(parsed.description, "Morning ride");
        assert_eq!(parsed.points.len(), 2);
        assert!((parsed.points[0].lat - 47.123456).abs() < 1e-6);
        assert!((parsed.points[1].altitude_m - 645.5).abs() < 0.1);
        assert_eq!(parsed.waypoints.len(), 1);
        assert_eq!(parsed.waypoints[0].name, "Start Cafe");
    }
}
