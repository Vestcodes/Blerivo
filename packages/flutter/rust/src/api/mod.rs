pub mod aggregate;
pub mod identify;
pub mod readings;
pub mod session;

#[flutter_rust_bridge::frb(init)]
pub fn init_app() {
    flutter_rust_bridge::setup_default_user_utils();
}
