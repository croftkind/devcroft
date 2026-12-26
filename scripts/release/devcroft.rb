cask "devcroft" do
  version "@VERSION@"
  sha256 "@SHA256@"

  url "https://github.com/croftkind/devcroft/releases/download/v#{version}/devcroft-v#{version}-aarch64-apple-darwin.zip"
  name "Devcroft"
  desc "Desktop workspace for agent-assisted development"
  homepage "https://github.com/croftkind/devcroft"

  depends_on arch: :arm64
  depends_on macos: :sonoma

  app "Devcroft.app"
end
