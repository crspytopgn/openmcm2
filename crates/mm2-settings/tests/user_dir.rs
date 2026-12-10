//! A front end's folder wins over `MM2_USER_DIR`, and only the first one
//! counts. (Its own test binary: the choice is for the whole process.)

use std::path::PathBuf;

#[test]
fn a_front_ends_folder_wins_and_stays() {
    std::env::set_var("MM2_USER_DIR", "/from/the/environment");
    assert_eq!(mm2_settings::user_dir(), PathBuf::from("/from/the/environment"));
    assert!(mm2_settings::set_user_dir(PathBuf::from("/data/openmcm2/user")));
    assert_eq!(mm2_settings::user_dir(), PathBuf::from("/data/openmcm2/user"));
    assert!(!mm2_settings::set_user_dir(PathBuf::from("/elsewhere")));
    assert_eq!(mm2_settings::user_dir(), PathBuf::from("/data/openmcm2/user"));
}
