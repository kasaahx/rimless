import React, { useState } from "react";
import { ArrowRightLeft, Laptop, Monitor, Play, Radio, ShieldCheck, Square, Wifi } from "lucide-react";
import type { DaemonStatusSnapshot } from "../types";

interface PeersPanelProps {
  snapshot: DaemonStatusSnapshot;
  daemonOnline: boolean;
  previewMode: boolean;
  onSwitchHost: (targetHostId?: string | null) => void;
  onStartDaemon: (pairCode: string) => void;
  onStopDaemon: () => void;
}

export const PeersPanel: React.FC<PeersPanelProps> = ({
  snapshot,
  daemonOnline,
  previewMode,
  onSwitchHost,
  onStartDaemon,
  onStopDaemon,
}) => {
  const [pairCode, setPairCode] = useState("123456");

  return (
    <div className="flex flex-col gap-3 rounded-2xl border border-slate-800/90 bg-[#0c0f17] p-4 shadow-xl">
      <div className="flex items-center justify-between">
        <div className="flex items-center gap-2">
          <Radio className="w-4 h-4 text-emerald-400" />
          <h2 className="text-xs font-semibold uppercase tracking-wide text-slate-200">
            Mesh Peers & Link Health
          </h2>
        </div>
        <span
          className={`inline-flex items-center gap-1.5 text-[11px] font-medium px-2 py-0.5 rounded-full border ${
            daemonOnline
              ? "bg-emerald-500/10 text-emerald-300 border-emerald-500/30"
              : previewMode
                ? "bg-sky-500/10 text-sky-300 border-sky-500/30"
                : "bg-amber-500/10 text-amber-300 border-amber-500/30"
          }`}
        >
          <span
            className={`w-1.5 h-1.5 rounded-full ${
              daemonOnline ? "bg-emerald-400" : previewMode ? "bg-sky-400" : "bg-amber-400"
            }`}
          />
          {daemonOnline ? `${snapshot.peers.length} connected` : previewMode ? "Preview" : "Offline"}
        </span>
      </div>

      {/* Daemon launcher when offline inside Tauri */}
      {!daemonOnline && !previewMode && (
        <div className="rounded-xl border border-amber-500/30 bg-amber-500/5 p-3 space-y-2.5">
          <p className="text-xs text-amber-200">
            No local Rimless mesh daemon detected. Start one directly with your shared pairing code:
          </p>
          <div className="flex items-center gap-2">
            <input
              type="text"
              value={pairCode}
              onChange={(e) => setPairCode(e.target.value)}
              placeholder="123456"
              className="w-28 rounded-lg bg-slate-900 border border-slate-700 px-2.5 py-1.5 text-xs font-mono text-slate-100 focus:outline-none focus:border-sky-500"
            />
            <button
              type="button"
              onClick={() => onStartDaemon(pairCode)}
              className="flex-1 inline-flex items-center justify-center gap-1.5 rounded-lg bg-sky-500 hover:bg-sky-400 text-slate-950 font-semibold text-xs py-1.5 px-3 transition cursor-pointer"
            >
              <Play className="w-3.5 h-3.5" />
              Start Mesh Daemon
            </button>
          </div>
        </div>
      )}

      {/* Local Host Card */}
      <div className="rounded-xl border border-sky-500/30 bg-sky-950/20 p-3">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-2">
            <Monitor className="w-4 h-4 text-sky-400" />
            <div>
              <div className="text-xs font-semibold text-slate-100">
                {snapshot.host_name} <span className="text-sky-400">(Local)</span>
              </div>
              <div className="text-[11px] font-mono text-slate-400">{snapshot.host_id}</div>
            </div>
          </div>
          <span className="text-[11px] px-2 py-0.5 rounded-md bg-slate-800/90 text-slate-300 border border-slate-700/70">
            {snapshot.os}
          </span>
        </div>
        <div className="mt-2 flex items-center justify-between text-[11px] text-slate-400">
          <span>State: <strong className="text-slate-200">{snapshot.control_state}</strong></span>
          <span>Uptime: <strong className="font-mono text-slate-300">{snapshot.uptime_secs}s</strong></span>
        </div>
      </div>

      {/* Connected Remote Peers */}
      <div className="space-y-2 max-h-[260px] overflow-y-auto pr-0.5">
        {snapshot.peers.length === 0 ? (
          <div className="rounded-xl border border-dashed border-slate-800 p-4 text-center text-xs text-slate-400">
            Listening on macOS AWDL & LAN mDNS...
            <br />
            Run <code className="text-sky-300">rimless start --pair-code 123456</code> on another Mac or Windows PC.
          </div>
        ) : (
          snapshot.peers.map((peer) => {
            const isActive = snapshot.active_target_host_id === peer.host_id;
            const rttMs =
              peer.last_heartbeat_rtt_us != null
                ? `${(peer.last_heartbeat_rtt_us / 1000).toFixed(2)} ms`
                : "—";
            return (
              <div
                key={peer.host_id}
                className={`rounded-xl border p-3 transition ${
                  isActive
                    ? "border-emerald-400/70 bg-emerald-950/25"
                    : "border-slate-800 bg-slate-900/40 hover:border-slate-700"
                }`}
              >
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2 min-w-0">
                    <Laptop className="w-4 h-4 text-emerald-400 shrink-0" />
                    <div className="min-w-0">
                      <div className="text-xs font-semibold text-slate-100 truncate">
                        {peer.host_name}
                      </div>
                      <div className="text-[11px] font-mono text-slate-400 truncate">
                        {peer.os} · SAS {peer.sas_code}
                      </div>
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => onSwitchHost(peer.host_id)}
                    className={`shrink-0 inline-flex items-center gap-1 rounded-lg px-2.5 py-1 text-[11px] font-semibold transition cursor-pointer ${
                      isActive
                        ? "bg-emerald-400 text-slate-950"
                        : "bg-slate-800 hover:bg-slate-700 text-slate-200 border border-slate-700"
                    }`}
                  >
                    <ArrowRightLeft className="w-3 h-3" />
                    {isActive ? "Active" : "Focus"}
                  </button>
                </div>

                <div className="mt-2.5 grid grid-cols-3 gap-1.5 text-[11px]">
                  <div className="rounded-lg bg-slate-950/70 px-2 py-1 border border-slate-800/80">
                    <div className="text-slate-500 flex items-center gap-1">
                      <Wifi className="w-3 h-3" /> Link
                    </div>
                    <div className="font-mono text-slate-200">
                      {peer.interface_name ?? peer.transport}
                    </div>
                  </div>
                  <div className="rounded-lg bg-slate-950/70 px-2 py-1 border border-slate-800/80">
                    <div className="text-slate-500">RTT</div>
                    <div className="font-mono text-emerald-300">{rttMs}</div>
                  </div>
                  <div className="rounded-lg bg-slate-950/70 px-2 py-1 border border-slate-800/80">
                    <div className="text-slate-500 flex items-center gap-1">
                      <ShieldCheck className="w-3 h-3" /> UDP
                    </div>
                    <div className="font-mono text-slate-200">
                      {peer.udp_datagrams_sent}/{peer.udp_datagrams_received}
                    </div>
                  </div>
                </div>
              </div>
            );
          })
        )}
      </div>

      {daemonOnline && (
        <button
          type="button"
          onClick={onStopDaemon}
          className="inline-flex items-center justify-center gap-1.5 rounded-lg border border-rose-500/30 bg-rose-500/10 hover:bg-rose-500/20 text-rose-300 text-xs py-1.5 transition cursor-pointer"
        >
          <Square className="w-3 h-3" />
          Stop Mesh Daemon
        </button>
      )}
    </div>
  );
};
