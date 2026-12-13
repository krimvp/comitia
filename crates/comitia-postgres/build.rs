fn main() {
    // Re-expand sqlx::migrate! when files are added or removed.
    println!("cargo:rerun-if-changed=../../migrations/postgres");
}
