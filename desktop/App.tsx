import { Text, View, mount, signal } from "nsh";
import { PreviewHost } from "devcroft-next/native";
import { type Connection, SpikeWorkbench } from "./screens/SpikeWorkbench";

type ConnectionState =
  | { kind: "connecting" }
  | { kind: "connected"; info: Connection }
  | { kind: "disconnected"; error: string };

function App() {
  const state = signal<ConnectionState>({ kind: "connecting" });

  const connect = async () => {
    state.set({ kind: "connecting" });
    try {
      const info = await PreviewHost.connect();
      state.set({ kind: "connected", info });
    } catch (error) {
      state.set({ kind: "disconnected", error: String(error) });
    }
  };

  void connect();

  return (
    <View class="flex-1 bg-[#14161b]">
      {() => {
        const connection = state();
        if (connection.kind === "connected") {
          return (
            <View class="flex-1 min-h-0">
              <View class="flex-row items-center justify-between border-b border-[#303440] bg-[#1c1f27] px-4 py-1.5">
                <Text class="text-xs font-semibold text-[#f3f4f6]">Connected</Text>
                <Text class="text-xs text-[#b8c0d0]">
                  {`Host ID  ${connection.info.hostId} · Protocol ${connection.info.protocolMajor} · ${connection.info.channel}`}
                </Text>
              </View>
              <SpikeWorkbench connection={connection.info} />
            </View>
          );
        }

        return (
          <View class="flex-1 p-8">
            <View class="gap-2">
              <Text class="text-2xl font-semibold text-[#f3f4f6]">Devcroft Next</Text>
              <Text class="text-sm text-[#aab2c2]">Local host</Text>
            </View>
            <View class="mt-6 max-w-[520px] gap-3 rounded-xl border border-[#303440] bg-[#1c1f27] p-5">
              <Text class="text-base font-semibold text-[#f3f4f6]">
                {() =>
                  state().kind === "connecting" ? "Connecting…" : "Disconnected"
                }
              </Text>
              <Text class="text-sm text-[#b8c0d0]">
                {() => {
                  const current = state();
                  return current.kind === "connecting"
                    ? "Looking for the preview host."
                    : current.kind === "disconnected"
                      ? current.error
                      : "";
                }}
              </Text>
              {() =>
                state().kind !== "connecting" ? (
                  <View
                    role="button"
                    onPress={() => void connect()}
                    class="self-start rounded-md bg-[#303c56] px-4 py-2"
                    focusVisibleStyle={{ borderColor: "#9db7ff", borderWidth: 1 }}
                    hoverStyle={{ backgroundColor: "#3e4e70" }}
                  >
                    <Text class="text-sm font-medium text-[#f0f4ff]">Retry</Text>
                  </View>
                ) : null
              }
            </View>
          </View>
        );
      }}
    </View>
  );
}

mount(App);
