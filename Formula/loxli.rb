class Loxli < Formula
  desc "Loxone Miniserver CLI — control lights, blinds, and automations from your terminal"
  homepage "https://github.com/discostu105/loxli"
  version "0.98.2"
  license "Apache-2.0"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/discostu105/loxli/releases/download/v#{version}/loxli-macos-aarch64"
      sha256 "fb8c1433d7c91b607c23272957722b5d85cd3a16558d3faa3699085761ca44d7"
    else
      url "https://github.com/discostu105/loxli/releases/download/v#{version}/loxli-macos-x86_64"
      sha256 "2369f7f38644eb7dd07ece5e1e770dd4229a0428b7becf4aefb83776ffc55a3b"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/discostu105/loxli/releases/download/v#{version}/loxli-linux-aarch64"
      sha256 "c2c8d014661a2e0fc75c9773f2b0d40d2e63328a9439e2326cc3ada1126933ca"
    else
      url "https://github.com/discostu105/loxli/releases/download/v#{version}/loxli-linux-x86_64"
      sha256 "7da34fa3721c2c9d835b9c6712e751104722105d9dc438d7250b64c32a7492ee"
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
