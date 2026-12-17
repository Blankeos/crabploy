use crabploy_types::{service_app_name, validate_app_name};

#[test]
fn names_up_to_40_characters_are_unchanged() {
    assert_eq!(
        service_app_name("chirpstack", "chirpstack"),
        "chirpstack-chirpstack"
    );
    assert_eq!(service_app_name("cms", "Events_DB"), "cms-events-db");
}

#[test]
fn long_service_app_names_are_shortened_to_a_stable_valid_name() {
    let long = service_app_name("owncloud-infinite-scale", "owncloud-infinite-scale-server");
    assert!(long.len() <= 40, "{long}");
    assert!(validate_app_name(&long).is_ok(), "{long}");
    assert_eq!(
        long,
        service_app_name("owncloud-infinite-scale", "owncloud-infinite-scale-server"),
        "the same input always gives the same name"
    );
    // another long name with the same first 31 characters does not collide
    let other = service_app_name("owncloud-infinite-scale", "owncloud-infinite-scale-proxy");
    assert_ne!(long, other);
    assert!(validate_app_name(&other).is_ok(), "{other}");
}
