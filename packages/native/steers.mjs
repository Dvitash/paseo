// omp's two-step Enter in the desktop composer: Enter while a turn runs steers
// it, and an empty Enter while a steer still waits interrupts the turn and
// sends the waiting steers at once (omp's abort_and_deliver_queue).

// The daemon's pending steers as the composer band draws them: one line each.
export function pendingSteers(agent) {
  return (agent.pendingSteers ?? []).map(({ messageId, text, state }) => ({
    id: messageId,
    text: (text ?? "")
      .match(/^.{0,320}/su)[0]
      .replace(/\s+/g, " ")
      .trim(),
    state,
  }));
}

// Per-agent band snapshots. The band must change before the ack that follows
// it on the wire, so it is emitted at once rather than with the directory's
// 50 ms batch. Equal snapshots are not re-sent; a freshly opened chat gets the
// current one.
export class SteerBands {
  #sent = new Map();

  constructor(emit, open) {
    this.emit = emit;
    this.open = open;
  }

  publish(id, items, fresh = false) {
    const key = JSON.stringify(items);
    if (!fresh && (this.#sent.get(id) ?? "[]") === key) return;
    if (items.length) this.#sent.set(id, key);
    else this.#sent.delete(id);
    if (this.open(id)) this.emit({ type: "steer", id, items });
  }

  // After a directory reload: agents that left it hold no steers any more.
  retain(present) {
    for (const id of [...this.#sent.keys()]) {
      if (!present(id)) this.publish(id, []);
    }
  }
}

// Steer sends whose daemon answer is outstanding, by the messageId the
// composer chose. The send awaits model changes and file reads before it
// reaches the daemon, so a force for it must wait for its answer.
export class SteerSends {
  #open = new Map();

  begin(messageId) {
    let settle;
    const answer = new Promise((resolve) => (settle = resolve));
    this.#open.set(messageId, answer);
    return (receipt) => {
      if (this.#open.get(messageId) === answer) this.#open.delete(messageId);
      settle(receipt ?? null);
    };
  }

  // The receipt, null when the send failed or never became a steer; undefined
  // when no send for it is outstanding (it was answered already).
  answer(messageId) {
    return this.#open.get(messageId);
  }
}

// Forces one steer, by messageId, at most once at a time: a duplicate request
// joins the one already waiting or on the wire. A force for a steer still
// being sent waits for that send and is skipped unless the daemon took it as
// a steer. The daemon itself never forces a steer twice and answers a steer
// that already left its queue with nothing forced.
export class ForceGate {
  #busy = new Map();

  constructor(sends) {
    this.sends = sends;
  }

  run(id, messageId, force) {
    const key = `${id}\n${messageId}`;
    let request = this.#busy.get(key);
    if (!request) {
      request = (async () => {
        const pending = this.sends.answer(messageId);
        if (pending) {
          const receipt = await pending;
          if (receipt?.dispatch !== "steered") return [];
        }
        return (await force(id, messageId)).forced;
      })();
      this.#busy.set(key, request);
      const done = () => {
        if (this.#busy.get(key) === request) this.#busy.delete(key);
      };
      request.then(done, done);
    }
    return request;
  }
}
