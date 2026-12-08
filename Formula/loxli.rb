class Loxli < Formula
  desc "Loxone Miniserver CLI — control lights, blinds, and automations from your terminal"
  homepage "https://github.com/discostu105/loxli"
  version "0.95.0"
  license "Apache-2.0"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/discostu105/loxli/releases/download/v#{version}/loxli-macos-aarch64"
      sha256 "3a74f2271a32661f6a59aa3ce0cab63ccce35cb08368016bbd5718a164d0112d"
    else
      url "https://github.com/discostu105/loxli/releases/download/v#{version}/loxli-macos-x86_64"
      sha256 "84b720d6dd9777d769965fc86e4a98b6dd53552af8525572caea7c858cf2d8d1"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/discostu105/loxli/releases/download/v#{version}/loxli-linux-aarch64"
      sha256 "6014862233ec8f979b615a7b89ce724c3d9f7b289e32b651c299b0e10516d1c0"
    else
      url "https://github.com/discostu105/loxli/releases/download/v#{version}/loxli-linux-x86_64"
      sha256 "61e672e97537173fc548b4b325a514f26febca95c579092f885f7edf7978a14a"
    end
  end

  def install
    binary = Dir.glob("loxli-*").first || "loxli"
    chmod 0755, binary
    bin.install binary => "loxli"
    bin.install_symlink "loxli" => "lox" # the old name

    generate_completions_from_executable(bin/"loxli", "completions")
  end

  test do
    assert_match "loxli", shell_output("#{bin}/loxli --help")
  end
end
