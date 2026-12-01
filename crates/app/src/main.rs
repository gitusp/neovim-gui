fn main() {
    neovim_gui::run(std::env::args_os().skip(1));
}
