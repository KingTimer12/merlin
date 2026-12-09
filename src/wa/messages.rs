//! Builders that turn Evolution-style request bodies into WA protobuf messages.
//! The generated structs are `#[non_exhaustive]`, so every message starts from
//! `Default` and has its fields assigned.

use wa::message::{buttons_message as bm, list_message as lm};
use whatsapp_rust::waproto::protobuf::MessageField;
use whatsapp_rust::waproto::whatsapp as wa;

pub struct ButtonSpec {
    pub id: String,
    pub text: String,
}

pub fn buttons(title: &str, body: &str, footer: &str, items: Vec<ButtonSpec>) -> wa::Message {
    let mut b = wa::message::ButtonsMessage::default();
    b.content_text = Some(body.to_owned());
    if !footer.is_empty() {
        b.footer_text = Some(footer.to_owned());
    }
    if title.is_empty() {
        b.header_type = Some(bm::HeaderType::EMPTY);
    } else {
        b.header_type = Some(bm::HeaderType::TEXT);
        b.header = Some(bm::Header::Text(title.to_owned()));
    }
    b.buttons = items
        .into_iter()
        .map(|s| {
            let mut t = bm::button::ButtonText::default();
            t.display_text = Some(s.text);
            let mut btn = bm::Button::default();
            btn.button_id = Some(s.id);
            btn.button_text = MessageField::some(t);
            btn.r#type = Some(bm::button::Type::RESPONSE);
            btn
        })
        .collect();
    let mut m = wa::Message::default();
    m.buttons_message = MessageField::some(b);
    m
}

pub struct RowSpec {
    pub id: String,
    pub title: String,
    pub description: String,
}
pub struct SectionSpec {
    pub title: String,
    pub rows: Vec<RowSpec>,
}

pub fn list(
    title: &str,
    body: &str,
    button: &str,
    footer: &str,
    sections: Vec<SectionSpec>,
) -> wa::Message {
    let mut l = wa::message::ListMessage::default();
    l.title = Some(title.to_owned());
    l.description = Some(body.to_owned());
    l.button_text = Some(button.to_owned());
    l.list_type = Some(lm::ListType::SINGLE_SELECT);
    if !footer.is_empty() {
        l.footer_text = Some(footer.to_owned());
    }
    l.sections = sections
        .into_iter()
        .map(|s| {
            let mut sec = lm::Section::default();
            sec.title = Some(s.title);
            sec.rows = s
                .rows
                .into_iter()
                .map(|r| {
                    let mut row = lm::Row::default();
                    row.row_id = Some(r.id);
                    row.title = Some(r.title);
                    if !r.description.is_empty() {
                        row.description = Some(r.description);
                    }
                    row
                })
                .collect();
            sec
        })
        .collect();
    let mut m = wa::Message::default();
    m.list_message = MessageField::some(l);
    m
}

pub fn location(lat: f64, lng: f64, name: &str, address: &str) -> wa::Message {
    let mut l = wa::message::LocationMessage::default();
    l.degrees_latitude = Some(lat);
    l.degrees_longitude = Some(lng);
    if !name.is_empty() {
        l.name = Some(name.to_owned());
    }
    if !address.is_empty() {
        l.address = Some(address.to_owned());
    }
    let mut m = wa::Message::default();
    m.location_message = MessageField::some(l);
    m
}

pub struct ContactSpec {
    pub full_name: String,
    pub phone: String,
    pub organization: String,
    pub email: String,
    pub url: String,
}

fn vcard_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace(',', "\\,")
        .replace(';', r"\;")
}

fn vcard(c: &ContactSpec) -> String {
    let digits: String = c.phone.chars().filter(char::is_ascii_digit).collect();
    let mut v = format!(
        "BEGIN:VCARD\nVERSION:3.0\nFN:{}\n",
        vcard_escape(&c.full_name)
    );
    if !c.organization.is_empty() {
        v += &format!("ORG:{};\n", vcard_escape(&c.organization));
    }
    if !c.email.is_empty() {
        v += &format!("EMAIL:{}\n", vcard_escape(&c.email));
    }
    if !c.url.is_empty() {
        v += &format!("URL:{}\n", vcard_escape(&c.url));
    }
    v += &format!("TEL;type=CELL;type=VOICE;waid={digits}:+{digits}\nEND:VCARD");
    v
}

pub fn contacts(list: Vec<ContactSpec>) -> wa::Message {
    let mk = |c: &ContactSpec| {
        let mut cm = wa::message::ContactMessage::default();
        cm.display_name = Some(c.full_name.clone());
        cm.vcard = Some(vcard(c));
        cm
    };
    let mut m = wa::Message::default();
    if list.len() == 1 {
        m.contact_message = MessageField::some(mk(&list[0]));
    } else {
        let mut arr = wa::message::ContactsArrayMessage::default();
        arr.display_name = Some(format!("{} contatos", list.len()));
        arr.contacts = list.iter().map(mk).collect();
        m.contacts_array_message = MessageField::some(arr);
    }
    m
}
