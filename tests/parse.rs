//! Checklist 3: OCR rows -> ParsedItem (owner: foundation; parse builder makes these pass).
mod common;
use common::*;
use poe_pad_pricecheck::*;

fn eq_ci(got: &str, want: &str, what: &str) {
    assert_eq!(norm(got), norm(want), "{what}: got {got:?}");
}

#[test]
fn sample_wand() {
    let p = parse::parse_rows(&wand_rows(), &wand_box(), Rarity::Rare);
    assert_eq!(p.rarity, Rarity::Rare);
    eq_ci(&p.name, "MORBID WEAVER", "name");
    eq_ci(&p.base_type, "CALLING WAND", "base");
    eq_ci(p.item_class.as_deref().unwrap_or(""), "WAND", "item class");
    assert_eq!(p.quality, Some(5));
    assert_eq!(p.gem_level, None);
    assert!(!p.corrupted);
    assert_eq!(p.header.len(), 2);
    assert_eq!(p.requirements.len(), 1);
    assert!(norm(&p.requirements[0]).starts_with("requireslevel49"), "{:?}", p.requirements);
    assert_lines_eq(&p.implicits, &["Minions deal 13% increased Damage"], "implicits");
    assert_lines_eq(
        &p.explicits,
        &[
            "48% increased Physical Damage",
            "Gain 7 Mana per Enemy Killed",
            "Minions deal 38% increased Damage",
            "Minions have 6% increased Attack and Cast Speed",
        ],
        "explicits",
    );
    assert_eq!(p.properties.len(), 5, "WAND, QUALITY, PHYS, CRIT, APS: {:?}", p.properties);
    assert_eq!(p.raw_rows.len(), 13);
}

fn rare_from_trade(name: &str, base: &str, implicits: &[&str], explicits: &[&str], quality: Option<u32>) {
    let s = ctrl_c_to_screen(&fetch_item_text(name));
    assert_eq!(s.rarity, Rarity::Rare);
    let p = parse::parse_rows(&s.rows, &s.item_box, Rarity::Rare);
    assert_eq!(p.rarity, Rarity::Rare, "{name}");
    eq_ci(&p.name, name, "name");
    eq_ci(&p.base_type, base, "base");
    eq_ci(p.item_class.as_deref().unwrap_or(""), "WAND", "item class");
    assert_eq!(p.quality, quality, "{name} quality");
    assert_lines_eq(&p.implicits, implicits, name);
    assert_lines_eq(&p.explicits, explicits, name);
    assert_eq!(p.requirements.len(), 1, "{name} requirements {:?}", p.requirements);
}

#[test]
fn trade_sample_vortex_thirst() {
    rare_from_trade(
        "Vortex Thirst",
        "Convoking Wand",
        &["Minions deal 28% increased Damage"],
        &[
            "+32 to maximum Mana",
            "Grants 20 Life per Enemy Hit",
            "Minions deal 44% increased Damage",
            "Minions have 76% increased Critical Strike Chance",
        ],
        None,
    );
}

#[test]
fn trade_sample_gale_cry() {
    rare_from_trade(
        "Gale Cry",
        "Convening Wand",
        &["Minions deal 24% increased Damage"],
        &[
            "18% increased Physical Damage",
            "+1 to Level of all Chaos Spell Skill Gems",
            "Minions deal 30% increased Damage",
            "+19 to Accuracy Rating",
            "Minions have 17% increased Attack and Cast Speed",
        ],
        None,
    );
}

#[test]
fn trade_sample_tempest_needle() {
    rare_from_trade(
        "Tempest Needle",
        "Calling Wand",
        &["Minions deal 16% increased Damage"],
        &[
            "Adds 6 to 12 Cold Damage to Spells",
            "10% increased Critical Strike Chance",
            "+19 to maximum Mana",
            "Minions deal 30% increased Damage",
        ],
        None,
    );
}

// Hand-made items in the Ctrl+C format (standard PoE tooltip layout; not from a real capture).

const GEM: &str = "Item Class: Skill Gems
Rarity: Gem
Eye of Winter of Transience
--------
Projectile, Spell, Cold
Level: 20 (Max)
Cost: 22 Mana
Cast Time: 0.70 sec
Critical Strike Chance: 6.00%
Quality: +20% (augmented)
--------
Requirements:
Level: 70
Dex: 58
Int: 134
--------
Fires a projectile that spirals outwards.
--------
Deals 45 to 68 Cold Damage
--------
Corrupted";

#[test]
fn hand_made_gem() {
    let s = ctrl_c_to_screen(GEM);
    let p = parse::parse_rows(&s.rows, &s.item_box, Rarity::Gem);
    assert_eq!(p.rarity, Rarity::Gem);
    eq_ci(&p.name, "Eye of Winter of Transience", "gem name");
    assert_eq!(p.gem_level, Some(20));
    assert_eq!(p.quality, Some(20));
    assert!(p.corrupted);
}

const CURRENCY: &str = "Item Class: Stackable Currency
Rarity: Currency
Divine Orb
--------
Stack Size: 3/20
--------
Randomises the numeric values of the random modifiers on an item
--------
Right click this item then left click a magic, rare or unique item to apply it.";

#[test]
fn hand_made_currency() {
    let s = ctrl_c_to_screen(CURRENCY);
    let p = parse::parse_rows(&s.rows, &s.item_box, Rarity::Currency);
    assert_eq!(p.rarity, Rarity::Currency);
    eq_ci(&p.name, "Divine Orb", "name");
    eq_ci(&p.base_type, "Divine Orb", "base");
    assert_eq!(p.stack_size, Some(3));
}

#[test]
fn currency_recognised_from_text_when_colour_unknown() {
    // normal vs currency header colours are close; "STACK SIZE" decides
    let s = ctrl_c_to_screen(CURRENCY);
    let p = parse::parse_rows(&s.rows, &s.item_box, Rarity::Unknown);
    assert_eq!(p.rarity, Rarity::Currency);
}

const UNIQUE: &str = "Item Class: Body Armours
Rarity: Unique
The Covenant
Spidersilk Robe
--------
Energy Shield: 280 (augmented)
--------
Requirements:
Level: 69
Int: 161
--------
Sockets: B-B-B-B-B-B
--------
Item Level: 84
--------
Socketed Gems are Supported by Level 22 Blasphemy
+150 to maximum Energy Shield
+35 to Intelligence
--------
The power of the witch is in the will of her followers.";

#[test]
fn hand_made_unique_with_flavour() {
    let s = ctrl_c_to_screen(UNIQUE);
    let p = parse::parse_rows(&s.rows, &s.item_box, Rarity::Unique);
    assert_eq!(p.rarity, Rarity::Unique);
    eq_ci(&p.name, "The Covenant", "name");
    eq_ci(&p.base_type, "Spidersilk Robe", "base");
    assert_eq!(p.item_class, None, "armour shows no class line");
    assert_eq!(p.explicits.len(), 3, "{:?}", p.explicits);
    assert_eq!(p.flavour.len(), 1, "{:?}", p.flavour);
    assert!(p.implicits.is_empty(), "{:?}", p.implicits);
}

#[test]
fn empty_rows_do_not_panic() {
    let p = parse::parse_rows(&[], &ItemBox::default(), Rarity::Unknown);
    assert!(p.name.is_empty());
}
