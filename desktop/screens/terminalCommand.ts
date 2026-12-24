// Bound a command's output independently of the prompt, shell echo and PTY packet boundaries.
// The shell expands the octal escapes, so the echoed command cannot match its own markers.
export function terminalCommand(command: string, id: string) {
  if (/[\x00-\x1f\x7f]/.test(command)) throw new Error("Use the live terminal for multiline input or control characters.");
  const quoted = command.replace(/'/g, "'\\''");
  const start = "\x1e" + id + "\x1f";
  const end = "\x1e" + id + ":";
  let started = false;
  let buffer = "";
  return {
    input: ` printf '\\036${id}\\037'; eval '${quoted}'; printf '\\036${id}:%s:%s\\037' "$?" "$PWD"\r`,
    read(chunk: string) {
      buffer += chunk;
      if (!started) {
        const index = buffer.indexOf(start);
        if (index < 0) {
          buffer = buffer.slice(-start.length);
          return;
        }
        started = true;
        buffer = buffer.slice(index + start.length);
      }
      buffer = buffer.slice(-65536);
      const index = buffer.lastIndexOf(end);
      const finish = index < 0 ? -1 : buffer.indexOf("\x1f", index);
      const result = finish < 0 ? undefined : buffer.slice(index + end.length, finish).match(/^(\d+):(.*)$/);
      const styled = buffer.slice(0, index < 0 ? undefined : index)
        .replace(/\x1b\][^\x07]*(?:\x07|\x1b\\)/g, "")
        .replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, (code) => code.endsWith("m") ? code : "")
        .replace(/\r\n/g, "\n").replace(/^[^\n]*\r/gm, "").replace(/[\x00-\x08\x0b-\x1a\x1c-\x1f]/g, "").trimEnd();
      const output = styled.replace(/\x1b\[[0-9;]*m/g, "").trimEnd();
      return { output, styled, code: result ? Number(result[1]) : undefined, cwd: result?.[2] };
    },
  };
}
