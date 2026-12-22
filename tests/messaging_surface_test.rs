//! Canned surfaces: a fluent builder that produces a2ui 1.0 messages.

use std::collections::HashSet;

use megh::messaging::{FileData, Reply, Scale, Schema, Surface};
use serde_json::{Value, json};

fn components(surface: Surface) -> Vec<Value> {
    surface.messages("s1")[1]["updateComponents"]["components"]
        .as_array()
        .unwrap()
        .clone()
}

fn of<'a>(all: &'a [Value], component: &str) -> Vec<&'a Value> {
    all.iter().filter(|c| c["component"] == component).collect()
}

fn by_id<'a>(all: &'a [Value], id: &Value) -> &'a Value {
    all.iter().find(|c| &c["id"] == id).unwrap()
}

fn texts(all: &[Value], ids: &Value) -> Vec<String> {
    ids.as_array()
        .unwrap()
        .iter()
        .map(|id| by_id(all, id)["text"].as_str().unwrap().to_string())
        .collect()
}

fn children(component: &Value) -> Vec<Value> {
    component["children"].as_array().unwrap().clone()
}

fn root(all: &[Value]) -> &Value {
    by_id(all, &json!("root"))
}

#[test]
fn the_messages_are_a2ui_one_point_zero_create_then_update() {
    let messages = Surface::new().text("Hello").messages("s1");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["version"], "1.0");
    assert_eq!(messages[0]["createSurface"]["surfaceId"], "s1");
    assert_eq!(messages[0]["createSurface"]["sendDataModel"], true);
    assert_eq!(messages[1]["version"], "1.0");
    assert_eq!(messages[1]["updateComponents"]["surfaceId"], "s1");
}

#[test]
fn the_top_level_is_a_column_named_root() {
    let all = components(Surface::new().text("Hello"));
    assert_eq!(root(&all)["component"], "Column");
    assert_eq!(texts(&all, &root(&all)["children"]), ["Hello"]);
}

#[test]
fn plain_text_is_an_a2ui_text() {
    let all = components(Surface::new().text("Hello").text("again"));
    assert_eq!(texts(&all, &root(&all)["children"]), ["Hello", "again"]);
    assert_eq!(of(&all, "Text").len(), 2);
}

#[test]
fn a_button_sends_its_event_and_shows_its_title() {
    let all = components(Surface::new().button("Yes", "approve"));
    let button = of(&all, "Button")[0];
    assert_eq!(button["action"]["event"]["name"], "approve");
    assert_eq!(by_id(&all, &button["child"])["text"], "Yes");
    assert_eq!(root(&all)["children"], json!([button["id"]]));
}

#[test]
fn one_button_alone_works() {
    let all = components(
        Surface::new()
            .text("Add to calendar?")
            .button("Yes", "approve"),
    );
    assert_eq!(of(&all, "Button").len(), 1);
    assert_eq!(children(root(&all)).len(), 2);
}

#[test]
fn a_field_is_a_row_of_its_name_and_its_value() {
    let all = components(Surface::new().field("Service", "Haircut"));
    let row = by_id(&all, &root(&all)["children"][0]);
    assert_eq!(row["component"], "Row");
    assert_eq!(texts(&all, &row["children"]), ["Service", "Haircut"]);
}

#[test]
fn a_row_holds_the_components_built_in_it() {
    let all = components(Surface::new().row(|r| r.button("Yes", "approve").button("No", "reject")));
    let row = by_id(&all, &root(&all)["children"][0]);
    assert_eq!(row["component"], "Row");
    let events = children(row)
        .iter()
        .map(|id| by_id(&all, id)["action"]["event"]["name"].clone())
        .collect::<Vec<_>>();
    assert_eq!(events, [json!("approve"), json!("reject")]);
}

#[test]
fn a_column_nests_inside_the_top_level() {
    let all = components(Surface::new().column(|c| c.text("Haircut").text("Dr. Rao")));
    let column = by_id(&all, &root(&all)["children"][0]);
    assert_eq!(column["component"], "Column");
    assert_eq!(texts(&all, &column["children"]), ["Haircut", "Dr. Rao"]);
}

#[test]
fn each_card_is_a_card_with_its_own_content() {
    let all = components(
        Surface::new()
            .card(|c| c.text("Haircut, 10:30").button("Pick", "pick:1"))
            .card(|c| c.text("Haircut, 11:30").button("Pick", "pick:2")),
    );
    let cards = of(&all, "Card");
    assert_eq!(cards.len(), 2);
    assert_eq!(
        children(root(&all)),
        cards.iter().map(|c| c["id"].clone()).collect::<Vec<_>>()
    );
    let inside = by_id(&all, &cards[1]["child"]);
    assert_eq!(
        by_id(&all, &inside["children"][0])["text"],
        "Haircut, 11:30"
    );
    assert_eq!(
        by_id(&all, &inside["children"][1])["action"]["event"]["name"],
        "pick:2"
    );
}

#[test]
fn a_carousel_is_a_horizontal_list_of_cards() {
    let slots = ["10:30", "11:30", "12:30"];
    let all = components(
        Surface::new().carousel(|s| slots.iter().fold(s, |s, slot| s.card(|c| c.text(slot)))),
    );
    let list = of(&all, "List")[0];
    assert_eq!(list["direction"], "horizontal");
    assert_eq!(
        children(list)
            .iter()
            .map(|id| by_id(&all, id)["component"].clone())
            .collect::<Vec<_>>(),
        vec![json!("Card"); 3]
    );
}

#[test]
fn input_choice_and_calendar_are_bound_to_the_data_model() {
    let all = components(
        Surface::new()
            .input("Your name", "name")
            .choice("slot", &[("10:30", "a"), ("11:30", "b")])
            .calendar("day"),
    );
    assert_eq!(of(&all, "TextField")[0]["value"], json!({"@path": "/name"}));
    assert_eq!(of(&all, "TextField")[0]["label"], "Your name");
    let picker = of(&all, "ChoicePicker")[0];
    assert_eq!(picker["value"], json!({"@path": "/slot"}));
    assert_eq!(
        picker["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["value"].clone())
            .collect::<Vec<_>>(),
        [json!("a"), json!("b")]
    );
    let date = of(&all, "DateTimeInput")[0];
    assert_eq!(date["value"], json!({"@path": "/day"}));
    assert_eq!(date["enableDate"], true);
}

#[test]
fn approval_shows_the_question_the_fields_and_approve_and_reject() {
    let all = components(Surface::approval(
        "Book it?",
        &[("Service", "Haircut"), ("Provider", "Dr. Rao")],
    ));
    let events = of(&all, "Button")
        .iter()
        .map(|b| b["action"]["event"]["name"].clone())
        .collect::<Vec<_>>();
    assert_eq!(events, [json!("approve"), json!("reject")]);
    assert!(of(&all, "Text").iter().any(|t| t["text"] == "Book it?"));
    assert_eq!(
        of(&all, "Row")
            .iter()
            .filter(|r| by_id(&all, &r["children"][0])["text"] == "Service")
            .count(),
        1
    );
}

#[test]
fn login_and_logout_open_the_given_url() {
    let all = components(Surface::login("https://app.example.com/login"));
    assert_eq!(
        of(&all, "Button")[0]["action"]["functionCall"]["@call"],
        "openUrl"
    );
    assert_eq!(
        of(&all, "Button")[0]["action"]["functionCall"]["args"]["url"],
        "https://app.example.com/login"
    );
    let all = components(Surface::logout("https://app.example.com/logout"));
    assert_eq!(
        of(&all, "Button")[0]["action"]["functionCall"]["args"]["url"],
        "https://app.example.com/logout"
    );
}

#[test]
fn selection_offers_the_options_and_counted_adds_a_number_field() {
    let plain = components(Surface::selection(
        "Pick",
        &[("Cut", "1"), ("Dye", "2")],
        false,
    ));
    assert_eq!(
        of(&plain, "ChoicePicker")[0]["options"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(of(&plain, "TextField").is_empty());
    let counted = components(Surface::selection("Pick", &[("Cut", "1")], true));
    assert_eq!(of(&counted, "TextField")[0]["variant"], "number");
}

#[test]
fn times_date_range_and_intake_are_the_matching_inputs() {
    assert_eq!(
        of(
            &components(Surface::times("When?", &[("10:30", "a")])),
            "ChoicePicker"
        )
        .len(),
        1
    );
    assert_eq!(
        of(&components(Surface::date("Day?")), "DateTimeInput").len(),
        1
    );
    assert_eq!(
        of(&components(Surface::range("Days?")), "DateTimeInput").len(),
        2
    );
    assert!(of(&components(Surface::intake()), "TextField").len() >= 3);
}

#[test]
fn feedback_is_words_icons_or_a_slider_with_a_comment() {
    let words = components(Surface::feedback(Scale::Words(&[
        "Excellent",
        "Good",
        "Bad",
    ])));
    assert_eq!(
        of(&words, "ChoicePicker")[0]["options"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let icons = components(Surface::feedback(Scale::Icons {
        icon: "star",
        count: 5,
    }));
    let stars = of(&icons, "Button");
    assert_eq!(stars.len(), 5);
    assert!(
        stars
            .iter()
            .all(|star| by_id(&icons, &star["child"])["component"] == "Icon"
                && by_id(&icons, &star["child"])["name"] == "star")
    );
    let slider = components(Surface::feedback(Scale::Slider { stops: 10 }));
    let slider = of(&slider, "Slider")[0];
    assert_eq!(
        (
            slider["min"].clone(),
            slider["max"].clone(),
            slider["value"].clone()
        ),
        (json!(1), json!(10), json!({"@path": "/rating"}))
    );
}

#[test]
fn feedback_is_sent_as_the_action_rating() {
    [
        Scale::Words(&["Excellent", "Good", "Bad"]),
        Scale::Slider { stops: 10 },
    ]
    .into_iter()
    .for_each(|scale| {
        let all = components(Surface::feedback(scale));
        let send = of(&all, "Button")[0];
        assert_eq!(send["action"]["event"]["name"], "rating");
        assert_eq!(
            send["action"]["event"]["context"]["rating"],
            json!({"@path": "/rating"})
        );
    });
}

#[test]
fn each_feedback_icon_sends_its_own_rating_with_the_comment() {
    let all = components(Surface::feedback(Scale::Icons {
        icon: "star",
        count: 3,
    }));
    let ratings = of(&all, "Button")
        .iter()
        .map(|star| star["action"]["event"].clone())
        .collect::<Vec<_>>();
    assert!(ratings.iter().all(|event| event["name"] == "rating"
        && event["context"]["comment"] == json!({"@path": "/comment"})));
    assert_eq!(
        ratings
            .iter()
            .map(|event| event["context"]["rating"].clone())
            .collect::<Vec<_>>(),
        [json!(1), json!(2), json!(3)]
    );
}

#[test]
fn a_text_area_is_a_long_text_field_bound_to_its_key() {
    let all = components(Surface::new().text_area("Notes", "notes"));
    let area = of(&all, "TextField")[0];
    assert_eq!(
        (
            area["label"].clone(),
            area["value"].clone(),
            area["variant"].clone()
        ),
        (
            json!("Notes"),
            json!({"@path": "/notes"}),
            json!("longText")
        )
    );
}

#[test]
fn the_feedback_comment_is_a_text_area() {
    [
        Scale::Words(&["good", "ok", "poor"]),
        Scale::Icons {
            icon: "star",
            count: 5,
        },
        Scale::Slider { stops: 5 },
    ]
    .into_iter()
    .for_each(|scale| {
        let all = components(Surface::feedback(scale));
        let comment = of(&all, "TextField")[0];
        assert_eq!(
            (comment["value"].clone(), comment["variant"].clone()),
            (json!({"@path": "/comment"}), json!("longText"))
        );
    });
}

#[test]
fn ids_are_unique_and_every_reference_exists() {
    let surface = Surface::new()
        .field("a", "b")
        .row(|r| r.button("Yes", "y"))
        .card(|c| c.column(|c| c.text("t")))
        .carousel(|s| s.card(|c| c.text("x")));
    let all = components(surface);
    let ids = all
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert_eq!(ids.len(), ids.iter().collect::<HashSet<_>>().len());
    let known = ids.iter().cloned().collect::<HashSet<_>>();
    let mut refs = all.iter().flat_map(|c| {
        let list = c["children"].as_array().cloned().unwrap_or_default();
        list.into_iter()
            .chain(c["child"].as_str().map(|s| json!(s)))
            .map(|v| v.as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    });
    assert!(refs.all(|r| known.contains(&r)));
}

#[derive(serde::Serialize)]
struct Booking {
    service: &'static str,
    provider: &'static str,
    time: &'static str,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
#[allow(dead_code)]
enum Tier {
    Basic,
    Gold,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
#[allow(dead_code)]
struct Town {
    city: String,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
#[allow(dead_code)]
struct Intake {
    name: String,
    age: u32,
    tier: Tier,
    born: chrono::NaiveDate,
    agreed: bool,
    town: Town,
    secret: String,
}

fn bound_to(all: &[Value]) -> Vec<Value> {
    all.iter()
        .filter(|c| c["value"].get("@path").is_some())
        .map(|c| c["value"]["@path"].clone())
        .collect()
}

#[test]
fn title_and_subtitle_lead_the_card_and_both_are_optional() {
    let all =
        components(Surface::new().card(|c| c.title("Booking").subtitle("Tomorrow").text("body")));
    let column = of(&all, "Column")
        .into_iter()
        .find(|c| c["id"] != "root")
        .unwrap();
    let shown = children(column)
        .iter()
        .map(|id| by_id(&all, id).clone())
        .collect::<Vec<_>>();
    assert!(shown[0]["text"].as_str().unwrap().contains("Booking"));
    assert_ne!(shown[0]["variant"], "caption");
    assert_eq!(
        (shown[1]["text"].clone(), shown[1]["variant"].clone()),
        (json!("Tomorrow"), json!("caption"))
    );
    assert_eq!(shown[2]["text"], "body");
    assert_eq!(
        of(&components(Surface::new().card(|c| c.text("body"))), "Text").len(),
        1
    );
}

#[test]
fn fields_show_each_property_of_a_value_in_its_order() {
    let booking = Booking {
        service: "Haircut",
        provider: "Dr. Rao",
        time: "10:30",
    };
    let all = components(
        Surface::new()
            .fields(&booking)
            .row(|r| r.button("Yes", "approve").button("No", "reject")),
    );
    let rows = children(root(&all))
        .iter()
        .map(|id| by_id(&all, id).clone())
        .filter(|c| c["component"] == "Row")
        .collect::<Vec<_>>();
    let shown = rows.iter().filter(|r| {
        children(r).len() == 2 && by_id(&all, &r["children"][0])["component"] == "Text"
    });
    assert_eq!(
        shown
            .map(|r| texts(&all, &r["children"]))
            .collect::<Vec<_>>(),
        [
            ["Service", "Haircut"],
            ["Provider", "Dr. Rao"],
            ["Time", "10:30"]
        ]
    );
}

#[test]
fn inputs_follow_the_schema_of_a_type_in_its_order() {
    let all = components(Surface::new().inputs(Schema::of::<Intake>()));
    assert_eq!(
        bound_to(&all),
        [
            json!("/name"),
            json!("/age"),
            json!("/tier"),
            json!("/born"),
            json!("/agreed"),
            json!("/town/city"),
            json!("/secret")
        ]
    );
    let at = |path: &str| {
        all.iter()
            .find(|c| c["value"]["@path"] == path)
            .unwrap()
            .clone()
    };
    assert_eq!(
        (
            at("/name")["component"].clone(),
            at("/name")["label"].clone()
        ),
        (json!("TextField"), json!("Name"))
    );
    assert_eq!(
        (
            at("/age")["component"].clone(),
            at("/age")["variant"].clone()
        ),
        (json!("TextField"), json!("number"))
    );
    assert_eq!(at("/tier")["component"], "ChoicePicker");
    assert_eq!(
        at("/tier")["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["value"].clone())
            .collect::<Vec<_>>(),
        [json!("Basic"), json!("Gold")]
    );
    assert_eq!(at("/born")["component"], "DateTimeInput");
    assert_eq!(at("/agreed")["component"], "CheckBox");
    assert_eq!(at("/town/city")["component"], "TextField");
}

#[test]
fn the_caller_drops_fields_a_form_should_not_show() {
    let all =
        components(Surface::new().inputs(Schema::of::<Intake>().without(&["secret", "town"])));
    assert_eq!(
        bound_to(&all),
        [
            json!("/name"),
            json!("/age"),
            json!("/tier"),
            json!("/born"),
            json!("/agreed")
        ]
    );
}

#[test]
fn any_json_schema_makes_inputs() {
    let schema = json!({"type": "object", "properties": {"email": {"type": "string"}, "count": {"type": "integer"}}});
    let all = components(Surface::new().inputs(Schema::from(schema)));
    assert_eq!(bound_to(&all), [json!("/email"), json!("/count")]);
}

#[test]
fn filled_data_is_the_data_model_the_inputs_show() {
    let schema = json!({"type": "object", "properties": {"email": {"type": "string"}}});
    let messages = Surface::new()
        .inputs(Schema::from(schema))
        .filled(&json!({"email": "ada@example.com"}))
        .messages("s1");
    assert_eq!(
        messages[0]["createSurface"]["dataModel"],
        json!({"email": "ada@example.com"})
    );
}

#[test]
fn a_button_carries_every_input_of_its_surface_in_its_context() {
    let surface = Surface::new()
        .card(|c| c.inputs(Schema::of::<Intake>().without(&["secret"])))
        .row(|r| r.button("Send", "submit"));
    let all = components(surface);
    let context = of(&all, "Button")[0]["action"]["event"]["context"].clone();
    let keys = ["name", "age", "tier", "born", "agreed", "town"];
    assert_eq!(
        context,
        Value::Object(
            keys.iter()
                .map(|k| (k.to_string(), json!({"@path": format!("/{k}")})))
                .collect()
        )
    );
}

#[test]
fn labels_are_strings_shown_with_the_message() {
    let all = components(Surface::new().text("Hi").labels(&["booking", "urgent"]));
    let first = by_id(&all, &root(&all)["children"][0]);
    assert_eq!(first["component"], "Row");
    assert_eq!(texts(&all, &first["children"]), ["booking", "urgent"]);
    assert_eq!(
        texts(&all, &json!([root(&all)["children"][1].clone()])),
        ["Hi"]
    );
}

#[test]
fn intake_is_the_client_schema_without_server_fields() {
    let paths = bound_to(&components(Surface::intake()));
    assert!(paths.contains(&json!("/first_name")) && paths.contains(&json!("/email")));
    assert!(
        !paths.contains(&json!("/tenant_id"))
            && !paths
                .iter()
                .any(|p| p.as_str().unwrap().starts_with("/attributes"))
    );
}

#[test]
fn every_component_id_is_an_identifier() {
    let surface = Surface::new()
        .row(|r| r.button("Yes", "y"))
        .card(|c| c.column(|c| c.text("t")))
        .carousel(|s| s.card(|c| c.text("x")));
    let identifier = |id: &str| {
        id.chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '_')
            && id.chars().all(|c| c.is_alphanumeric() || c == '_')
    };
    let all = components(surface);
    let bad = all
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .filter(|id| !identifier(id))
        .collect::<Vec<_>>();
    assert!(bad.is_empty(), "{bad:?}");
}

fn well_formed(all: &[Value]) -> bool {
    let ids = all
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    let known = ids.iter().cloned().collect::<HashSet<_>>();
    let refs = all.iter().flat_map(|c| {
        c["children"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .chain(c.get("child").cloned())
    });
    ids.len() == known.len()
        && refs
            .map(|r| r.as_str().unwrap().to_string())
            .all(|r| known.contains(&r))
}

#[derive(serde::Serialize)]
struct Line {
    item: &'static str,
    unit_price: &'static str,
    quantity: u32,
}

#[test]
fn an_image_shows_its_url_with_its_text() {
    let all = components(Surface::new().image("https://cdn.example.com/oil.png", "Argan hair oil"));
    let image = of(&all, "Image")[0];
    assert_eq!(
        (image["url"].clone(), image["description"].clone()),
        (
            json!("https://cdn.example.com/oil.png"),
            json!("Argan hair oil")
        )
    );
    assert_eq!(root(&all)["children"], json!([image["id"]]));
}

#[test]
fn canned_surfaces_nest_inside_a_card_or_a_column() {
    let intake = components(
        Surface::new().card(|c| c.title("Before we start").column(|_| Surface::intake())),
    );
    assert!(well_formed(&intake));
    assert!(bound_to(&intake).contains(&json!("/first_name")));
    let login = components(
        Surface::new()
            .text("Log in to see your bookings.")
            .column(|_| Surface::login("https://example.com/login")),
    );
    assert!(well_formed(&login));
    assert_eq!(
        of(&login, "Button")[0]["action"]["functionCall"]["args"]["url"],
        "https://example.com/login"
    );
    let twice = components(
        Surface::new()
            .column(|_| Surface::date("Day?"))
            .column(|_| Surface::date("Again?")),
    );
    assert!(well_formed(&twice));
    assert_eq!(of(&twice, "DateTimeInput").len(), 2);
}

#[test]
fn rows_are_a_header_then_one_row_per_item() {
    let lines = [
        Line {
            item: "Haircut",
            unit_price: "$40.00",
            quantity: 1,
        },
        Line {
            item: "Hair oil",
            unit_price: "$12.00",
            quantity: 2,
        },
    ];
    let all = components(Surface::new().rows(&lines));
    assert!(well_formed(&all));
    let shown = of(&all, "Row")
        .iter()
        .map(|r| texts(&all, &r["children"]))
        .collect::<Vec<_>>();
    assert_eq!(
        shown,
        [
            vec!["Item", "Unit price", "Quantity"],
            vec!["Haircut", "$40.00", "1"],
            vec!["Hair oil", "$12.00", "2"]
        ]
    );
}

#[test]
fn a_label_is_the_schema_title_or_the_property_name_made_readable() {
    let schema = json!({"type": "object", "properties": {"postal_code": {"type": "string"}, "dob": {"type": "string", "title": "Date of birth"}, "agreed": {"type": "boolean"}}});
    let all = components(Surface::new().inputs(Schema::from(schema)));
    let labels = all
        .iter()
        .filter(|c| c.get("label").is_some())
        .map(|c| c["label"].clone())
        .collect::<Vec<_>>();
    assert_eq!(
        labels,
        [
            json!("Postal code"),
            json!("Date of birth"),
            json!("Agreed")
        ]
    );
}

fn file(uri: &str, mime_type: &str, name: &str) -> FileData {
    FileData {
        file_uri: uri.into(),
        mime_type: mime_type.into(),
        display_name: name.into(),
    }
}

#[test]
fn an_attachment_is_megh_s_component_bound_to_its_key_and_its_files_are_answered() {
    let all = components(
        Surface::new()
            .attachment("Photos", "photos")
            .button("Send", "submit"),
    );
    let picker = of(&all, "Attachment")[0];
    assert_eq!(
        (
            picker["catalogId"].clone(),
            picker["label"].clone(),
            picker["value"].clone()
        ),
        (
            json!("azuik.com:megh"),
            json!("Photos"),
            json!({"@path": "/photos"})
        )
    );
    assert_eq!(
        of(&all, "Button")[0]["action"]["event"]["context"],
        json!({"photos": {"@path": "/photos"}})
    );
    assert!(well_formed(&all));
}

#[test]
fn file_data_is_in_the_form_a_model_takes() {
    assert_eq!(
        serde_json::to_value(file("https://x/a", "image/png", "a.png")).unwrap(),
        json!({"fileUri": "https://x/a", "mimeType": "image/png", "displayName": "a.png"})
    );
}

#[test]
fn attached_files_preview_by_media_type_and_each_has_a_download_button() {
    let files = [
        file("https://x/a", "image/png", "a.png"),
        file("https://x/b", "audio/mpeg", "b.mp3"),
        file("https://x/c", "video/mp4", "c.mp4"),
        file("https://x/d", "application/pdf", "d.pdf"),
    ];
    let all = components(Surface::new().attached(&files));
    let url = |component: &str| {
        of(&all, component)
            .iter()
            .map(|c| c["url"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        (url("Image"), url("AudioPlayer"), url("Video")),
        (
            vec![json!("https://x/a")],
            vec![json!("https://x/b")],
            vec![json!("https://x/c")]
        )
    );
    let downloads = of(&all, "Button")
        .iter()
        .map(|b| b["action"]["functionCall"]["args"]["url"].clone())
        .collect::<Vec<_>>();
    assert_eq!(
        downloads,
        ["https://x/a", "https://x/b", "https://x/c", "https://x/d"]
            .map(|uri| json!(format!("{uri}?download")))
    );
    assert!(well_formed(&all));
}

// ── Quick replies ───────────────────────────────────────────────────────────────────────────────────────────────────
//
// `quick_replies(key, replies)`: a row of buttons, one per reply (at most 13); a press sends the action `key` with
// `{key: value}` in its context; a reply with an icon shows the icon before its label.

fn replies() -> Surface {
    Surface::new().quick_replies(
        "service",
        &[
            Reply::new("Men's Haircut", "mens_haircut").icon("content_cut"),
            Reply::new("Hair Color", "hair_color"),
        ],
    )
}

#[test]
fn a_quick_reply_sends_its_key_with_its_value() {
    let all = components(replies());
    let events = of(&all, "Button")
        .iter()
        .map(|button| button["action"]["event"].clone())
        .collect::<Vec<_>>();
    assert_eq!(
        events
            .iter()
            .map(|event| event["name"].clone())
            .collect::<Vec<_>>(),
        [json!("service"), json!("service")]
    );
    assert_eq!(
        events
            .iter()
            .map(|event| event["context"]["service"].clone())
            .collect::<Vec<_>>(),
        [json!("mens_haircut"), json!("hair_color")]
    );
    assert_eq!(by_id(&all, &root(&all)["children"][0])["component"], "Row");
}

#[test]
fn a_quick_reply_shows_its_icon_before_its_label() {
    let all = components(replies());
    let buttons = of(&all, "Button");
    let with_icon = by_id(&all, &buttons[0]["child"]);
    assert_eq!(with_icon["component"], "Row");
    let parts = children(with_icon)
        .iter()
        .map(|id| by_id(&all, id).clone())
        .collect::<Vec<_>>();
    assert_eq!(
        (parts[0]["component"].clone(), parts[0]["name"].clone()),
        (json!("Icon"), json!("content_cut"))
    );
    assert_eq!(parts[1]["text"], "Men's Haircut");
    assert_eq!(by_id(&all, &buttons[1]["child"])["text"], "Hair Color");
}

#[test]
fn there_are_at_most_thirteen_quick_replies() {
    let many = (0..20)
        .map(|n| Reply::new(&n.to_string(), &n.to_string()))
        .collect::<Vec<_>>();
    assert_eq!(
        of(
            &components(Surface::new().quick_replies("n", &many)),
            "Button"
        )
        .len(),
        13
    );
}

// ── Filled data in a button's context ───────────────────────────────────────────────────────────────────────────────

#[test]
fn a_buttons_context_carries_the_filled_data_too() {
    let all = components(
        Surface::new()
            .input("Name", "name")
            .button("Go", "go")
            .filled(&json!({"service": "mens_haircut"})),
    );
    let context = of(&all, "Button")[0]["action"]["event"]["context"].clone();
    assert_eq!(
        context,
        json!({"name": {"@path": "/name"}, "service": {"@path": "/service"}})
    );
}

// ── Schema::only ────────────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn only_keeps_the_named_properties() {
    let client = Schema::of::<megh::booking::client::Client>().only(&[
        "first_name",
        "last_name",
        "email",
        "mobile_phone",
    ]);
    let all = components(Surface::new().inputs(client));
    let bound = of(&all, "TextField")
        .iter()
        .map(|field| field["value"]["@path"].as_str().unwrap().to_string())
        .collect::<HashSet<_>>();
    assert_eq!(
        bound,
        ["/first_name", "/last_name", "/email", "/mobile_phone"]
            .map(String::from)
            .into_iter()
            .collect()
    );
}

// ── A ready-made a2ui surface (Surface::a2ui) ───────────────────────────────────────────────────────────────────────
//
// `Surface::a2ui(messages)`: every message kept, in order, with its own surfaceId. The component `root` is renamed
// `content` (and what names it follows); a list with `createSurface` gets the frame's `root` holding `content`.

fn order() -> Vec<Value> {
    vec![
        json!({"version": "1.0", "createSurface": {"surfaceId": "order", "catalogId": "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"}}),
        json!({"version": "1.0", "updateComponents": {"surfaceId": "order", "components": [
            {"id": "root", "component": "Column", "children": ["item", "send"]},
            {"id": "item", "component": "Text", "text": "Shampoo"},
            {"id": "send", "component": "Button", "child": "sendt", "action": {"event": {"name": "buy", "context": {"sku": 7}}}},
            {"id": "sendt", "component": "Text", "text": "Buy"}
        ]}}),
        json!({"version": "1.0", "updateDataModel": {"surfaceId": "order", "path": "/status", "value": "open"}}),
    ]
}

fn all_components(messages: &[Value]) -> Vec<Value> {
    messages
        .iter()
        .flat_map(|m| {
            [
                m["createSurface"]["components"].clone(),
                m["updateComponents"]["components"].clone(),
            ]
        })
        .filter_map(|c| c.as_array().cloned())
        .flatten()
        .collect()
}

#[test]
fn a_ready_made_list_keeps_every_message_in_order_with_its_own_surface_id() {
    let messages = Surface::a2ui(order()).messages("ignored");
    let kinds = messages
        .iter()
        .map(|m| {
            ["createSurface", "updateComponents", "updateDataModel"]
                .into_iter()
                .find(|kind| m.get(*kind).is_some())
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        kinds,
        ["createSurface", "updateComponents", "updateDataModel"]
    );
    assert!(messages.iter().all(|m| {
        m.as_object()
            .unwrap()
            .values()
            .any(|body| body["surfaceId"] == "order")
    }));
    assert_eq!(
        messages[2]["updateDataModel"],
        json!({"surfaceId": "order", "path": "/status", "value": "open"})
    );
}

#[test]
fn a_ready_made_root_is_renamed_content_under_the_frames_root() {
    let all = all_components(&Surface::a2ui(order()).messages("ignored"));
    assert_eq!(root(&all)["children"], json!(["content"]));
    assert_eq!(
        by_id(&all, &json!("content"))["children"],
        json!(["item", "send"])
    );
    assert_eq!(all.iter().filter(|c| c["id"] == "root").count(), 1);
}

#[test]
fn a_ready_made_components_actions_are_kept_as_they_are() {
    let all = all_components(&Surface::a2ui(order()).messages("ignored"));
    assert_eq!(
        by_id(&all, &json!("send"))["action"],
        json!({"event": {"name": "buy", "context": {"sku": 7}}})
    );
}

#[test]
fn a_root_given_in_create_surface_is_renamed_too() {
    let created = vec![
        json!({"version": "1.0", "createSurface": {"surfaceId": "hi", "components": [{"id": "root", "component": "Text", "text": "Hello"}]}}),
    ];
    let all = all_components(&Surface::a2ui(created).messages("ignored"));
    assert_eq!(by_id(&all, &json!("content"))["text"], "Hello");
    assert_eq!(root(&all)["children"], json!(["content"]));
}

#[test]
fn an_update_only_list_is_renamed_and_not_framed() {
    let update = vec![
        json!({"version": "1.0", "updateComponents": {"surfaceId": "order", "components": [{"id": "root", "component": "Column", "children": ["item"]}]}}),
    ];
    let messages = Surface::a2ui(update).messages("ignored");
    assert_eq!(messages.len(), 1);
    let all = all_components(&messages);
    assert_eq!(
        all.iter().map(|c| c["id"].clone()).collect::<Vec<_>>(),
        [json!("content")]
    );
}

#[test]
fn a_delete_is_sent_as_it_is() {
    let delete = vec![json!({"version": "1.0", "deleteSurface": {"surfaceId": "order"}})];
    assert_eq!(Surface::a2ui(delete.clone()).messages("ignored"), delete);
}

fn properties(schema: Schema) -> Vec<String> {
    Value::from(schema)["properties"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

#[test]
fn a_component_is_the_entity_schema_without_tenant_id_id_and_deleted_at_in_its_order() {
    use megh::booking::client::Client;
    let all = properties(Schema::of::<Client>());
    let kept = all
        .iter()
        .filter(|name| !["tenant_id", "id", "deleted_at"].contains(&name.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    assert!(all.contains(&"deleted_at".to_string()) && all.contains(&"tenant_id".to_string()));
    assert_eq!(
        properties(Schema::component::<Client>()),
        [kept, vec!["weight".to_string()]].concat()
    );
}

#[test]
fn a_component_keeps_read_only_fields_and_attributes() {
    let kept = properties(Schema::component::<megh::booking::client::Client>());
    [
        "created_at",
        "updated_at",
        "attributes",
        "first_name",
        "email",
    ]
    .iter()
    .for_each(|name| assert!(kept.contains(&name.to_string()), "{name} missing: {kept:?}"));
}

#[test]
fn a_component_narrows_with_without_and_only() {
    use megh::booking::client::Client;
    let without = properties(Schema::component::<Client>().without(&["birth_date", "attributes"]));
    assert!(
        !without.contains(&"birth_date".to_string())
            && !without.contains(&"attributes".to_string())
            && without.contains(&"email".to_string())
    );
    assert_eq!(
        properties(Schema::component::<Client>().only(&["first_name", "email"])),
        ["email", "first_name"]
    );
}

#[test]
fn a_default_dropped_field_is_kept_by_starting_from_the_whole_schema() {
    let kept = properties(
        Schema::of::<megh::booking::client::Client>().without(&["tenant_id", "deleted_at"]),
    );
    assert!(kept.contains(&"id".to_string()) && !kept.contains(&"tenant_id".to_string()));
}

#[test]
fn a_component_value_is_an_object_schema_with_its_field_descriptions() {
    let schema = Value::from(Schema::component::<megh::booking::client::Client>());
    assert_eq!(schema["type"], "object");
    assert_eq!(
        schema["properties"]["role"]["description"],
        "What it is, such as patient or supplier."
    );
}

fn described(schema: Schema) -> Value {
    let schema = Value::from(schema);
    assert_eq!(schema["type"], "object");
    let undescribed = schema["properties"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, p)| p["description"].as_str().is_none_or(str::is_empty))
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    assert!(undescribed.is_empty(), "no description: {undescribed:?}");
    schema
}

#[test]
fn a_subscription_is_a_described_component_whose_status_is_an_enum() {
    let schema = described(Schema::component::<megh::billing::Subscription>());
    assert_eq!(
        constraint(&schema["properties"]["status"])["enum"],
        json!(["trialing", "active", "past_due", "canceled", "expired"])
    );
    assert!(
        schema["properties"]["tenant_id"].is_null()
            && schema["properties"]["id"].is_null()
            && !schema["properties"]["plan_id"].is_null()
    );
}

#[test]
fn a_plan_price_is_a_described_component_whose_interval_is_an_enum() {
    let schema = described(Schema::component::<megh::billing::PlanPrice>());
    assert_eq!(
        constraint(&schema["properties"]["interval"])["enum"],
        json!(["monthly", "yearly"])
    );
}

#[test]
fn an_add_on_is_a_described_component_whose_type_is_an_enum() {
    let schema = described(Schema::component::<megh::billing::AddOn>());
    assert_eq!(
        constraint(&schema["properties"]["type"])["enum"],
        json!(["recurring", "one_time"])
    );
    assert_eq!(
        constraint(&schema["properties"]["interval"])["enum"],
        json!(["monthly", "yearly"])
    );
}

#[test]
fn plans_and_subscription_items_are_described_components() {
    described(Schema::component::<megh::billing::Plan>());
    described(Schema::component::<megh::billing::SubscriptionItem>());
}

#[test]
fn a_field_left_out_is_no_longer_required() {
    let schema =
        Value::from(Schema::component::<megh::booking::client::Client>().without(&["last_name"]));
    let required = schema["required"].as_array().unwrap();
    assert!(
        !required.contains(&json!("tenant_id"))
            && !required.contains(&json!("last_name"))
            && required.contains(&json!("first_name")),
        "{required:?}"
    );
    let only = Value::from(Schema::component::<megh::booking::client::Client>().only(&["email"]));
    assert!(only["required"].as_array().unwrap().is_empty());
}

/// What an a2ui property constrains its literal to: `DynamicString`'s union, its string branch constrained.
fn constraint(property: &Value) -> Value {
    assert_eq!(
        property["oneOf"][1]["$ref"],
        "common_types.json#/$defs/DataBinding"
    );
    assert_eq!(
        property["oneOf"][2]["$ref"],
        "common_types.json#/$defs/FunctionCall"
    );
    let mut literal = property["oneOf"][0].clone();
    assert_eq!(
        literal.as_object_mut().unwrap().remove("type"),
        Some(json!("string"))
    );
    literal
}

fn reference(property: &Value) -> &str {
    property["$ref"].as_str().unwrap()
}

#[test]
fn a_component_property_is_the_a2ui_dynamic_type_of_its_value() {
    let plan = Value::from(Schema::component::<megh::billing::Plan>());
    let price = Value::from(Schema::component::<megh::billing::PlanPrice>());
    assert_eq!(
        reference(&plan["properties"]["name"]),
        "common_types.json#/$defs/DynamicString"
    );
    assert_eq!(
        reference(&price["properties"]["base_price"]),
        "common_types.json#/$defs/DynamicNumber"
    );
    assert_eq!(
        reference(&plan["properties"]["active"]),
        "common_types.json#/$defs/DynamicBoolean"
    );
    assert_eq!(
        reference(&plan["properties"]["features"]),
        "common_types.json#/$defs/DynamicStringList"
    );
    assert_eq!(
        reference(&plan["properties"]["metadata"]),
        "common_types.json#/$defs/DynamicValue"
    );
    assert_eq!(
        plan["properties"]["name"]["description"],
        "The plan's name, as a customer sees it."
    );
}

#[test]
fn a_component_string_keeps_its_format_as_a_constraint_on_a_literal() {
    let schema = Value::from(Schema::component::<megh::booking::client::Client>());
    assert_eq!(
        constraint(&schema["properties"]["birth_date"]),
        json!({"format": "date"})
    );
    assert_eq!(
        constraint(&schema["properties"]["gender"])["enum"],
        json!(["male", "female", "other", "unknown"])
    );
}

#[test]
fn a_component_has_a_weight_in_a_row_or_column() {
    let schema = Value::from(Schema::component::<megh::booking::client::Client>());
    assert_eq!(schema["properties"]["weight"]["type"], "number");
    assert!(
        schema["properties"]["weight"]["description"]
            .as_str()
            .unwrap()
            .contains("Row or Column")
    );
}

#[test]
fn a_component_is_described_as_its_entity_not_as_a_flattened_part() {
    let schema = Value::from(Schema::component::<megh::booking::client::Client>());
    assert_eq!(
        schema["description"],
        "Who books an appointment, a person or a pet."
    );
}

#[test]
fn each_billing_component_is_described() {
    [
        Value::from(Schema::component::<megh::billing::Plan>()),
        Value::from(Schema::component::<megh::billing::PlanPrice>()),
        Value::from(Schema::component::<megh::billing::AddOn>()),
        Value::from(Schema::component::<megh::billing::Subscription>()),
        Value::from(Schema::component::<megh::billing::SubscriptionItem>()),
    ]
    .iter()
    .for_each(|schema| {
        assert!(
            schema["description"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            "{schema}"
        )
    });
}
