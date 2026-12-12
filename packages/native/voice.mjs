import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { accessSync, constants } from "node:fs";
import { delimiter, join } from "node:path";

const format = "audio/pcm;rate=16000;bits=16";
const ffmpegOptions = ["-nostdin", "-loglevel", "error"];
const pulseOptions = [
  "--raw",
  "--channels=1",
  "--format=s16le",
  "--latency-msec=40",
  "--client-name=Paseo",
];

function available(command) {
  return process.env.PATH?.split(delimiter).some((dir) => {
    try {
      accessSync(join(dir, command), constants.X_OK);
      return true;
    } catch {
      return false;
    }
  });
}

function captureCommand() {
  if (available("parec")) return ["parec", ...pulseOptions, "--rate=16000"];
  if (!available("ffmpeg")) {
    throw new Error("Microphone unavailable: install parec or FFmpeg with PulseAudio support.");
  }
  return [
    "ffmpeg",
    ...ffmpegOptions,
    "-f",
    "pulse",
    "-i",
    "default",
    "-ac",
    "1",
    "-ar",
    "16000",
    "-f",
    "s16le",
    "pipe:1",
  ];
}

function selectPlayback() {
  const paplay = available("paplay");
  const ffmpeg = available("ffmpeg");
  if (!paplay && !ffmpeg) {
    throw new Error("Playback unavailable: install paplay or FFmpeg with PulseAudio support.");
  }
  return (type) => {
    const pcm = /^(?:audio\/)?pcm(?:;|$)/i.test(type);
    const rate = /;\s*rate=(\d+)/i.exec(type)?.[1] ?? "24000";
    if (pcm && paplay) return ["paplay", ...pulseOptions, `--rate=${rate}`];
    if (!ffmpeg) throw new Error(`Install FFmpeg with PulseAudio support to play ${type} audio.`);
    const input = pcm ? ["-f", "s16le", "-ac", "1", "-ar", rate] : [];
    return [
      "ffmpeg",
      ...ffmpegOptions,
      ...input,
      "-protocol_whitelist",
      "pipe",
      "-i",
      "pipe:0",
      "-f",
      "pulse",
      "Paseo",
    ];
  };
}

// Neither microphone data nor playback diagnostics belong on the bridge's stdout.
function audioProcess([command, ...args], capture, done) {
  const child = spawn(command, args, {
    stdio: capture ? ["ignore", "pipe", "pipe"] : ["pipe", "ignore", "pipe"],
  });
  let diagnostic = "";
  child.stderr.setEncoding("utf8").on("data", (text) => {
    diagnostic = (diagnostic + text).slice(-1000);
  });
  child.on("error", done);
  (child.stdout ?? child.stdin).on("error", done);
  child.once("close", (code, signal) => {
    const detail = diagnostic.trim() || `exited with ${signal ?? code}`;
    done(code === 0 ? undefined : new Error(`${command}: ${detail}`), signal);
  });
  return child;
}

export function installVoice(core, emit) {
  let active;
  // The daemon changes the agent's configuration asynchronously. A rapid toggle
  // must not let an old disable overtake the next enable on this socket.
  let modeChange = Promise.resolve();

  function state(id, state, result) {
    emit({ type: "voice.state", id, state, ...result });
  }

  function interrupt(session) {
    session.groups.clear();
    session.player?.kill("SIGKILL");
    session.player = undefined;
  }

  function stop(session, error, text) {
    if (active !== session) return;
    active = undefined;
    session.unsubscribe();
    clearTimeout(session.drainTimer);
    session.recorder?.kill("SIGKILL");
    session.recorder?.stdout.destroy();
    session.pending = undefined;
    interrupt(session);
    if (core.isConnected) {
      if (session.dictationId && text === undefined) {
        try {
          core.cancelDictationStream(session.dictationId);
        } catch (cause) {
          error ??= cause;
        }
      } else if (session.enabled) {
        modeChange = modeChange
          .then(() => core.isConnected && core.setVoiceMode(false))
          .catch((cause) => {
            if (!active) state(session.id, "idle", { error: cause.message });
          });
      }
    }
    state(session.id, "idle", error ? { error: error.message } : text ? { text } : undefined);
  }

  function playNext(session) {
    if (session.player || active !== session) return;
    const group = session.groups.values().next().value;
    const chunk = group?.chunks.get(group.next);
    if (!chunk) return;
    group.chunks.delete(group.next);
    const player = audioProcess(session.playbackCommand(chunk.format), false, (error) => {
      if (active !== session || session.player !== player) return;
      if (error) return stop(session, error);
      session.player = undefined;
      if (++group.next > group.last) session.groups.delete(group.id);
      // The daemon waits for playback, not just receipt, before sending the next sentence.
      core
        .audioPlayed(chunk.id)
        .then(() => playNext(session))
        .catch((cause) => stop(session, cause));
    });
    session.player = player;
    player.stdin.end(Buffer.from(chunk.audio, "base64"));
  }

  function voiceMessage(session, type, payload) {
    if (type === "voice_input_state" && payload.isSpeaking) interrupt(session);
    if (type !== "audio_output" || !payload.isVoiceMode || !session.recorder) return;
    const id = payload.groupId ?? payload.id;
    const index = payload.chunkIndex ?? 0;
    let group = session.groups.get(id);
    if (!group) {
      group = { id, chunks: new Map(), next: 0, last: Infinity };
      session.groups.set(id, group);
    }
    if (index < group.next) return;
    group.chunks.set(index, payload);
    if (payload.isLastChunk ?? payload.chunkIndex === undefined) group.last = index;
    playNext(session);
  }

  function finishIfDelivered(session) {
    if (!session.stopped || session.pending || session.submitted) return;
    if (!session.seq) return stop(session, new Error("No microphone audio was captured."));
    const finalSeq = session.seq - 1;
    clearTimeout(session.drainTimer);
    if (session.ack < finalSeq) {
      session.drainTimer = setTimeout(() => {
        stop(session, new Error("Dictation upload timed out."));
      }, 30000);
      return;
    }
    session.submitted = true;
    core
      .finishDictationStream(session.dictationId, finalSeq)
      .then(({ text }) => stop(session, undefined, text.trim() || session.partial))
      .catch((cause) => stop(session, cause));
  }

  function message(session, { type, payload }) {
    if (active !== session) return;
    try {
      if (!session.dictationId) return voiceMessage(session, type, payload);
      if (payload?.dictationId !== session.dictationId) return;
      if (type === "dictation_stream_error") stop(session, new Error(payload.error));
      if (type === "dictation_stream_partial") session.partial = payload.text.trim();
      if (type === "dictation_stream_ack" && payload.ackSeq > session.ack) {
        session.ack = payload.ackSeq;
        finishIfDelivered(session);
      }
    } catch (cause) {
      stop(session, cause);
    }
  }

  function record(session, command) {
    const recorder = audioProcess(command, true, (error, signal) => {
      if (active !== session) return;
      if (!session.finishing || (error && signal !== "SIGKILL")) {
        return stop(session, error ?? new Error("Microphone capture stopped unexpectedly."));
      }
      // 'close' follows the last stdout read, including a short final segment.
      session.stopped = true;
      finishIfDelivered(session);
    });
    session.recorder = recorder;
    recorder.stdout.on("readable", () => {
      try {
        // One second per dictation segment; 40 ms for live voice detection.
        while (active === session) {
          const bytes = recorder.stdout.read(session.dictationId ? 32000 : 1280);
          if (!bytes) break;
          const audio = bytes.toString("base64", 0, bytes.length - (bytes.length % 2));
          if (!audio) continue;
          if (session.pending) {
            session.pending.push(audio);
          } else if (session.dictationId) {
            core.sendDictationStreamChunk(session.dictationId, session.seq++, audio, format);
          } else {
            core.sendVoiceAudioChunk(audio, format).catch((cause) => stop(session, cause));
          }
        }
      } catch (cause) {
        stop(session, cause);
      }
    });
    state(session.id, session.dictationId ? "recording" : "voice");
  }

  async function start(id, dictation) {
    if (active?.id === id) return;
    if (active) stop(active);
    if (!core.isConnected) return state(id, "idle", { error: "Not connected to Paseo." });
    const session = { id, groups: new Map() };
    active = session;
    session.unsubscribe = core.subscribeRawMessages((event) => message(session, event));
    try {
      const command = captureCommand();
      if (dictation) {
        // Keep the opening words while the server readies its recognizer.
        Object.assign(session, {
          dictationId: randomUUID(),
          seq: 0,
          ack: -1,
          partial: "",
          pending: [],
        });
        record(session, command);
        await core.startDictationStream(session.dictationId, format);
        if (active !== session) return;
        for (const audio of session.pending) {
          core.sendDictationStreamChunk(session.dictationId, session.seq++, audio, format);
        }
        session.pending = undefined;
        finishIfDelivered(session);
      } else {
        session.playbackCommand = selectPlayback();
        state(id, "processing");
        modeChange = modeChange
          .then(async () => {
            if (active !== session) return;
            await core.setVoiceMode(true, id);
            if (active !== session) {
              if (core.isConnected) await core.setVoiceMode(false);
              return;
            }
            session.enabled = true;
            record(session, command);
          })
          .catch((cause) => stop(session, cause));
        await modeChange;
      }
    } catch (cause) {
      stop(session, cause);
    }
  }

  return {
    handle({ type, id }) {
      if (type === "voice.start" || type === "voice.enable")
        return start(id, type === "voice.start");
      if (!active || active.id !== id) return;
      if (type === "voice.cancel" || type === "voice.disable") return stop(active);
      if (type === "voice.finish" && active.dictationId && !active.finishing) {
        active.finishing = true;
        active.recorder.kill("SIGKILL");
        state(id, "processing");
      }
    },
    close() {
      if (!active) return;
      stop(
        active,
        core.isConnected ? undefined : new Error("Voice stopped: disconnected from Paseo."),
      );
    },
  };
}
