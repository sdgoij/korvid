// node:os — host OS facts over the system bridge. Host calls happen lazily so
// compiled snapshots evaluate the module without touching the bridge.

function bridge() {
  const native = globalThis.__korvid;
  if (native === undefined || native === null || typeof native.osSystemInfo !== "function") {
    throw new Error("korvid: node:os is not available in this host");
  }
  return native;
}

function systemInfo() {
  return JSON.parse(bridge().osSystemInfo());
}

function computeEol() {
  try {
    const proc = globalThis.process;
    if (proc !== undefined && proc !== null && proc.platform === "win32") {
      return "\r\n";
    }
  } catch (error) {
    void error;
  }
  return "\n";
}

export const EOL = computeEol();
export const devNull = EOL === "\r\n" ? "\\\\.\\nul" : "/dev/null";

export function platform() {
  return bridge().processPlatform();
}

export function arch() {
  return bridge().processArch();
}

export function type() {
  return systemInfo().type;
}

export function release() {
  return systemInfo().release;
}

export function version() {
  return systemInfo().version;
}

export function hostname() {
  return systemInfo().hostname;
}

export function homedir() {
  return bridge().osHomedir();
}

export function tmpdir() {
  return bridge().osTmpdir();
}

export function totalmem() {
  return systemInfo().totalmem;
}

export function freemem() {
  return systemInfo().freemem;
}

export function uptime() {
  return systemInfo().uptime;
}

export function loadavg() {
  return systemInfo().loadavg;
}

export function cpus() {
  return systemInfo().cpus;
}

export function endianness() {
  return systemInfo().endianness;
}

export function machine() {
  return systemInfo().machine;
}

export function availableParallelism() {
  return systemInfo().availableParallelism;
}

export function userInfo() {
  return JSON.parse(bridge().osUserInfo());
}

// Network interface discovery is not wired to the host yet; an empty map is
// the valid "no interfaces" shape.
export function networkInterfaces() {
  return {};
}

export const constants = {
  get signals() {
    return JSON.parse(bridge().osConstants()).signals;
  },
};

const os = {
  get EOL() {
    return computeEol();
  },
  get devNull() {
    return computeEol() === "\r\n" ? "\\\\.\\nul" : "/dev/null";
  },
  platform,
  arch,
  type,
  release,
  version,
  hostname,
  homedir,
  tmpdir,
  totalmem,
  freemem,
  uptime,
  loadavg,
  cpus,
  endianness,
  machine,
  availableParallelism,
  userInfo,
  networkInterfaces,
  constants,
};

export default os;
