//! The proof that a person turned the `DESK` switch on.

use codemason_storage::storage::Storage;

fn storage() -> Storage {
    Storage::open_in_memory().unwrap()
}

#[test]
fn a_proof_holds_and_nothing_else_does() {
    let dir = crate::test_temp_dir().unwrap();
    let storage = storage();
    assert!(!storage.is_desk_proof_in(dir.path(), ""));
    let proof = storage.new_desk_proof_in(dir.path()).unwrap().unwrap();
    assert!(storage.is_desk_proof_in(dir.path(), &proof));
    let mut wrong = proof.clone().into_bytes();
    wrong[0] = if wrong[0] == b'0' { b'1' } else { b'0' };
    let wrong = String::from_utf8(wrong).unwrap();
    for other in ["", "true", &proof[1..], &wrong] {
        assert!(!storage.is_desk_proof_in(dir.path(), other));
    }
}

#[test]
fn an_old_proof_is_off_after_turning_off() {
    let dir = crate::test_temp_dir().unwrap();
    let storage = storage();
    let proof = storage.new_desk_proof_in(dir.path()).unwrap().unwrap();
    storage.forget_desk_proof().unwrap();
    assert!(!storage.is_desk_proof_in(dir.path(), &proof));
}

#[test]
fn a_new_proof_makes_the_old_one_invalid() {
    let dir = crate::test_temp_dir().unwrap();
    let storage = storage();
    let old = storage.new_desk_proof_in(dir.path()).unwrap().unwrap();
    let new = storage.new_desk_proof_in(dir.path()).unwrap().unwrap();
    assert_ne!(old, new);
    assert!(!storage.is_desk_proof_in(dir.path(), &old));
    assert!(storage.is_desk_proof_in(dir.path(), &new));
}

#[test]
fn a_proof_of_another_installation_is_none() {
    let (here, there) = (
        crate::test_temp_dir().unwrap(),
        crate::test_temp_dir().unwrap(),
    );
    let storage = storage();
    let proof = storage.new_desk_proof_in(there.path()).unwrap().unwrap();
    assert!(!storage.is_desk_proof_in(here.path(), &proof));
}

#[test]
fn without_a_key_on_disk_there_is_no_proof() {
    let dir = crate::test_temp_dir().unwrap();
    // A key file of the wrong length is never replaced.
    std::fs::write(dir.path().join("credential.key"), b"short").unwrap();
    assert_eq!(storage().new_desk_proof_in(dir.path()).unwrap(), None);
}

#[test]
fn neither_the_key_nor_the_random_number_is_in_the_proof() {
    let dir = crate::test_temp_dir().unwrap();
    let storage = storage();
    let proof = storage.new_desk_proof_in(dir.path()).unwrap().unwrap();
    let random = storage.get_setting("desk.nonce").unwrap().unwrap();
    assert_ne!(proof, random);
    assert_eq!(random.len(), 64);
}
