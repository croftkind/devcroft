import { Text, View, mount, signal } from "nsh";
import { PreviewHost } from "devcroft-next/native";

type Connection = Awaited<ReturnType<typeof PreviewHost.connect>>;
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
    <View class="flex-1 bg-[#14161b] p-8">
      <View class="gap-2">
        <Text class="text-2xl font-semibold text-[#f3f4f6]">Devcroft Next</Text>
        <Text class="text-sm text-[#aab2c2]">Local host</Text>
      </View>
      <View class="mt-6 max-w-[520px] gap-3 rounded-xl border border-[#303440] bg-[#1c1f27] p-5">
        <Text class="text-base font-semibold text-[#f3f4f6]">
          {() => {
            switch (state().kind) {
              case "connecting": return "Connecting…";
              case "connected": return "Connected";
              case "disconnected": return "Disconnected";
            }
          }}
        </Text>
        <Text class="text-sm text-[#b8c0d0]">
          {() => {
            const connection = state();
            switch (connection.kind) {
              case "connecting": return "Looking for the preview host.";
              case "connected": return `Host ID  ${connection.info.hostId}\nProtocol  ${connection.info.protocolMajor} · ${connection.info.channel}`;
              case "disconnected": return connection.error;
            }
          }}
        </Text>
        {() => state().kind !== "connecting" ? (
          <View
            role="button"
            onPress={() => void connect()}
            class="self-start rounded-md bg-[#303c56] px-4 py-2"
            focusVisibleStyle={{ borderColor: "#9db7ff", borderWidth: 1 }}
            hoverStyle={{ backgroundColor: "#3e4e70" }}
          >
            <Text class="text-sm font-medium text-[#f0f4ff]">
              {() => state().kind === "disconnected" ? "Retry" : "Check connection"}
            </Text>
          </View>
        ) : null}
      </View>
    </View>
  );
}

mount(App);
