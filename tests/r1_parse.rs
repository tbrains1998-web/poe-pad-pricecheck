//! Round 1 parse checks (owner: parse fixer): usage text on jewels/maps (B2), magic map bases (B12),
//! divination cards with a weak colour hint (B1 parse side). Hand-made Ctrl+C texts in the standard PoE
//! tooltip layout (not real captures).
mod common;
use common::*;
use poe_pad_pricecheck::*;

fn eq_ci(got: &str, want: &str, what: &str) {
    assert_eq!(norm(got), norm(want), "{what}: got {got:?}");
}

const RARE_JEWEL: &str = "Item Class: Jewels
Rarity: Rare
Grim Spark
Cobalt Jewel
--------
Item Level: 84
--------
+12% to Lightning Resistance
10% increased maximum Energy Shield
+6 to Intelligence
--------
Place into an allocated Jewel Socket on the Passive Skill Tree. Right click to remove from the Socket.";

#[test]
fn rare_jewel_usage_text_is_not_a_mod() {
    let s = ctrl_c_to_screen(RARE_JEWEL);
    let p = parse::parse_rows(&s.rows, &s.item_box, Rarity::Rare);
    assert_eq!(p.rarity, Rarity::Rare);
    eq_ci(&p.base_type, "Cobalt Jewel", "base");
    assert_lines_eq(
        &p.explicits,
        &["+12% to Lightning Resistance", "10% increased maximum Energy Shield", "+6 to Intelligence"],
        "explicits",
    );
    assert!(p.implicits.is_empty(), "{:?}", p.implicits);
}

const RARE_MAP: &str = "Item Class: Maps
Rarity: Rare
Nightmare Spires
Cemetery Map
--------
Map Tier: 14
Item Quantity: +73% (augmented)
Item Rarity: +36% (augmented)
Monster Pack Size: +25% (augmented)
Quality: +20% (augmented)
--------
Item Level: 81
--------
Monsters deal 92% extra Physical Damage as Fire
Monsters have 40% increased Area of Effect
Players have 40% less Recovery Rate of Life and Energy Shield
Area has patches of Burning Ground
--------
Travel to this Map by using it in a personal Map Device. Maps can only be used once.";

#[test]
fn rare_map_usage_text_is_not_a_mod() {
    let s = ctrl_c_to_screen(RARE_MAP);
    let p = parse::parse_rows(&s.rows, &s.item_box, Rarity::Rare);
    assert_eq!(p.rarity, Rarity::Rare);
    eq_ci(&p.base_type, "Cemetery Map", "base");
    assert_eq!(parse::map_tier(&p), Some(14));
    assert_eq!(p.quality, Some(20));
    assert_eq!(p.explicits.len(), 4, "{:?}", p.explicits);
    assert!(norm(&p.explicits[0]).starts_with("monstersdeal92%"), "{:?}", p.explicits);
    assert!(p.implicits.is_empty(), "{:?}", p.implicits);
}

const UNIQUE_JEWEL: &str = "Item Class: Jewels
Rarity: Unique
Watcher's Eye
Prismatic Jewel
--------
Limited to: 1
--------
Item Level: 86
--------
4% increased maximum Energy Shield
5% increased maximum Life
6% increased maximum Mana
--------
One need not be a god
to command the respect of one.
--------
Place into an allocated Jewel Socket on the Passive Skill Tree. Right click to remove from the Socket.";

#[test]
fn unique_jewel_flavour_and_usage() {
    let s = ctrl_c_to_screen(UNIQUE_JEWEL);
    let p = parse::parse_rows(&s.rows, &s.item_box, Rarity::Unique);
    assert_eq!(p.rarity, Rarity::Unique);
    eq_ci(&p.name, "Watcher's Eye", "name");
    eq_ci(&p.base_type, "Prismatic Jewel", "base");
    assert_eq!(p.explicits.len(), 3, "{:?}", p.explicits);
    assert_eq!(p.flavour.len(), 2, "{:?}", p.flavour);
    assert!(norm(&p.flavour[0]).starts_with("oneneednot"), "{:?}", p.flavour);
    assert!(p.implicits.is_empty(), "{:?}", p.implicits);
}

const MAGIC_FLASK: &str = "Item Class: Life Flasks
Rarity: Magic
Bubbling Divine Life Flask of Staunching
--------
Recovers 2400 Life over 7.00 Seconds
Consumes 15 of 45 Charges on use
Currently has 0 Charges
--------
Requirements:
Level: 60
--------
Item Level: 84
--------
50% increased Amount Recovered
Instant Recovery when on Low Life
Grants Immunity to Bleeding for 4 seconds if used while Bleeding
--------
Right click to drink. Can only hold charges while in belt. Refills as you kill monsters.";

#[test]
fn magic_flask_usage_text_is_not_a_mod() {
    let s = ctrl_c_to_screen(MAGIC_FLASK);
    let p = parse::parse_rows(&s.rows, &s.item_box, Rarity::Magic);
    eq_ci(&p.base_type, "Divine Life Flask", "base");
    assert_eq!(p.explicits.len(), 3, "{:?}", p.explicits);
    assert!(p.implicits.is_empty(), "{:?}", p.implicits);
}

const MAGIC_MAP: &str = "Item Class: Maps
Rarity: Magic
Cold River Map of Exposure
--------
Map Tier: 13
Item Quantity: +12% (augmented)
--------
Item Level: 80
--------
Players have -10% to all maximum Resistances
--------
Travel to this Map by using it in a personal Map Device. Maps can only be used once.";

#[test]
fn magic_map_keeps_its_whole_base() {
    let s = ctrl_c_to_screen(MAGIC_MAP);
    let p = parse::parse_rows(&s.rows, &s.item_box, Rarity::Magic);
    assert_eq!(p.rarity, Rarity::Magic);
    eq_ci(&p.base_type, "Cold River Map", "base");
    assert_eq!(parse::map_tier(&p), Some(13));
    assert_lines_eq(&p.explicits, &["Players have -10% to all maximum Resistances"], "explicits");
}

const CARD: &str = "Item Class: Divination Cards
Rarity: Divination Card
The Doctor
--------
Stack Size: 1/8
--------
Headhunter
Leather Belt
--------
A doctor's job is to find the cause.";

#[test]
fn divination_card_with_weak_hint_is_stacked_currency() {
    // detect never gives DivinationCard; parse keeps Currency and ninja also tries the card list for it
    for hint in [Rarity::Normal, Rarity::Unknown, Rarity::Currency] {
        let s = ctrl_c_to_screen(CARD);
        let p = parse::parse_rows(&s.rows, &s.item_box, hint);
        assert_eq!(p.rarity, Rarity::Currency, "hint {hint:?}");
        eq_ci(&p.name, "The Doctor", "name");
        eq_ci(&p.base_type, "The Doctor", "base");
        assert_eq!(p.stack_size, Some(1));
    }
    let s = ctrl_c_to_screen(CARD);
    let p = parse::parse_rows(&s.rows, &s.item_box, Rarity::DivinationCard);
    assert_eq!(p.rarity, Rarity::DivinationCard);
}
