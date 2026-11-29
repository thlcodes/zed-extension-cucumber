fn main() {
    eprintln!("[flutter-bdd] LSP server started");
    if let Err(error) = flutter_bdd_lsp::server::run() {
        eprintln!("[flutter-bdd] fatal: {error}");
        std::process::exit(1);
    }
}
