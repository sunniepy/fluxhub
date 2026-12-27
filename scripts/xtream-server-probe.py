#!/usr/bin/env python3
"""Xtream Codes 真实服务端差异只读体检（不修改服务端、不落盘凭据/原始响应）。

用法（推荐用环境变量传凭据，避免命令行历史泄露）：
    XTREAM_BASE=https://host:port XTREAM_USER=xxx XTREAM_PASS=yyy \
        python scripts/xtream-server-probe.py --out report.json

可选命令行：--base / --user / --pass / --timeout 25 / --insecure
输出：终端摘要 + JSON 报告（base_url 仅保留 scheme://host:port，不含凭据与原始正文）。
对照口径：FluxHub 0.6.96 客户端实现（s4_sources.rs::XtreamSource + net_transport.rs::WinHttpTransport）。
"""
import argparse
import collections
import gzip
import ipaddress
import json
import os
import ssl
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

UA = "FluxHub/0.7"
GZIP_MAGIC = b"\x1f\x8b"
MAX_SERIES_BYTES = 48 * 1024 * 1024  # XTREAM_SERIES_MAX_BYTES（2026-12-26 由 8 MiB 上调）
MAX_TEXT_BYTES = 56 * 1024 * 1024    # VODHUB_MAX_TEXT（vodhub 读体上限；其它入口仍 16 MiB）
SPECIAL_CRED_CHARS = set("&?#%+ /\\[]=")


def type_of(v):
    if v is None:
        return "null"
    if isinstance(v, bool):
        return "bool"
    if isinstance(v, int):
        return "int"
    if isinstance(v, float):
        return "float"
    if isinstance(v, str):
        return "str"
    if isinstance(v, list):
        return "array"
    if isinstance(v, dict):
        return "object"
    return type(v).__name__


def field_types(rows, fields):
    out = {}
    for k in fields:
        c = collections.Counter()
        sample = {}
        for r in rows:
            if not isinstance(r, dict):
                c["non_object"] += 1
                continue
            t = type_of(r.get(k))
            c[t] += 1
            if t not in ("missing", "null", "int", "float", "str", "bool") and k not in sample:
                sample[t] = str(r.get(k))[:80]
            if t in ("int", "float", "str", "bool") and k not in sample:
                sample[t] = str(r.get(k))[:80]
        out[k] = {"types": dict(c), "sample": sample}
    return out


class Probe:
    def __init__(self, base, user, password, timeout=25, insecure=False):
        self.base = base.rstrip("/")
        self.user = user
        self.password = password
        self.timeout = timeout
        self.ctx = ssl._create_unverified_context() if insecure else None
        u = urllib.parse.urlparse(base)
        self.base_redacted = f"{u.scheme}://{u.netloc}"
        self.risks = []
        self.endpoints = {}

    def risk(self, code, severity, detail):
        self.risks.append({"code": code, "severity": severity, "detail": detail})

    def fetch(self, action, extra=None):
        """返回 dict：status/headers/raw_len/text_len/encoding/elapsed/value/error。"""
        params = [("username", self.user), ("password", self.password)]
        if action:
            params.append(("action", action))
        if extra:
            params.extend(extra)
        url = f"{self.base}/player_api.php?{urllib.parse.urlencode(params)}"
        # 与客户端协商一致（客户端 2026-12-26 #7 起发 `gzip, br, zstd`）；探测脚本不引第三方解压库，
        # 只协商 gzip（urllib 不自动解压，下方按魔数/头处理），服务端若硬回 br/zstd 记一条 low 提示。
        req = urllib.request.Request(url, headers={"User-Agent": UA, "Accept-Encoding": "gzip"})
        t0 = time.monotonic()
        rec = {
            "action": action or "(auth)",
            "url_redacted": f"{self.base_redacted}/player_api.php?" +
                            urllib.parse.urlencode([(k, "***" if k in ("username", "password") else v)
                                                    for k, v in params]),
        }
        try:
            with urllib.request.urlopen(req, timeout=self.timeout, context=self.ctx) as resp:
                raw = resp.read()
                rec["status"] = resp.status
                rec["content_encoding"] = resp.headers.get("Content-Encoding", "")
                rec["content_type"] = resp.headers.get("Content-Type", "")
                rec["retry_after"] = resp.headers.get("Retry-After", "")
        except urllib.error.HTTPError as e:
            raw = e.read()
            rec["status"] = e.code
            rec["content_encoding"] = e.headers.get("Content-Encoding", "")
            rec["content_type"] = e.headers.get("Content-Type", "")
            rec["retry_after"] = e.headers.get("Retry-After", "")
            rec["error"] = f"HTTP {e.code}"
        except Exception as e:
            rec["status"] = 0
            rec["elapsed_ms"] = round((time.monotonic() - t0) * 1000)
            rec["error"] = f"{type(e).__name__}: {e}"
            return rec
        rec["elapsed_ms"] = round((time.monotonic() - t0) * 1000)
        rec["raw_len"] = len(raw)
        rec["gzip_magic"] = raw.startswith(GZIP_MAGIC)
        enc = (rec["content_encoding"] or "").lower()
        if enc in ("br", "zstd"):
            # 客户端（0.6.96 第 18 次重建起）已能解：br 按 Content-Encoding、zstd 按魔数 28 B5 2F FD
            # （或 Content-Encoding）。探测脚本未解压，所以跳过后续体积检查并记一条 low 提示。
            self.risk("COMPRESSED_ALT_ENCODING", "low",
                      f"{rec['action']} 返回 Content-Encoding: {enc}（忽略协商）；"
                      "客户端已支持 br/zstd 解码（br 按响应头、zstd 按帧魔数），不影响解析；"
                      "探测脚本未解压，此项体积检查跳过")
            rec["value"] = None
            rec["parse_error"] = f"探测脚本未解压 {enc}（客户端支持）"
            return rec
        if enc in ("compress", "deflate"):
            self.risk("COMPRESSED_UNSUPPORTED", "medium",
                      f"{rec['action']} 返回 Content-Encoding: {enc}；客户端只解 gzip/br/zstd，"
                      "此编码不在协商范围（Accept-Encoding 未声明），会落入 JSON 解析失败")
            rec["value"] = None
            rec["parse_error"] = f"不支持的压缩编码 {enc}"
            return rec
        if rec["gzip_magic"]:
            try:
                text_bytes = gzip.decompress(raw)
            except Exception as e:
                rec["parse_error"] = f"gzip 解压失败: {e}"
                return rec
        else:
            text_bytes = raw
        rec["text_len"] = len(text_bytes)
        if text_bytes.startswith(b"\xef\xbb\xbf"):
            self.risk("UTF8_BOM", "low",
                      f"{rec['action']} 带 UTF-8 BOM；客户端已剥离 BOM 再解析（2026-12-26 #10）")
            text_bytes = text_bytes[3:]
        if rec["status"] >= 400:
            st = rec["status"]
            if st in (401, 403):
                hint = "客户端归为 E_SOURCE_AUTH（鉴权失败）"
            elif st == 429:
                ra = rec["retry_after"] or "-"
                hint = (f"客户端报 HTTP 429 限流文案且不重试；带 Retry-After（={ra}）时按它报"
                        "「请 N 秒后重试」并对该源冷却（冷却期内不发请求）")
            elif st >= 500:
                hint = ("客户端只重试 1 次；带 Retry-After 且 >2 秒时跳过重试直接冷却，"
                        "持续 5xx 说明服务端异常")
            else:
                hint = "客户端报 Network 错误"
            self.risk("HTTP_ERROR_" + str(st), "high", f"{rec['action']} 返回 HTTP {st}；{hint}")
            rec["body_preview"] = text_bytes[:160].decode("utf-8", "replace")
            return rec
        if rec["raw_len"] > MAX_TEXT_BYTES:
            self.risk("TRANSPORT_MAX_BYTES", "high",
                      f"{rec['action']} 压缩/原始体 {rec['raw_len']} B > 56 MiB vodhub 读体上限")
        if rec["text_len"] > MAX_TEXT_BYTES:
            self.risk("GUNZIP_MAX_BYTES", "high",
                      f"{rec['action']} 解压后 {rec['text_len']} B > 56 MiB gunzip_limited 上限")
        if action == "get_series" and rec["text_len"] > MAX_SERIES_BYTES:
            self.risk("SERIES_MAX_BYTES", "high",
                      f"get_series 解压后 {rec['text_len']} B > XTREAM_SERIES_MAX_BYTES (48 MiB)，"
                      "客户端报 E_SOURCE_PARSE，用户看到搜不到/解析失败")
        try:
            rec["value"] = json.loads(text_bytes.decode("utf-8"))
        except Exception as e:
            rec["parse_error"] = f"JSON 解析失败: {e}"
            self.risk("JSON_PARSE", "high", f"{rec['action']} JSON 解析失败：{e}")
        return rec

    def run(self):
        # 凭据特殊字符：客户端自 2026-12-26 起对 query 与路径段统一 percent-encode（差异报告 #9），
        # 仅提示残余风险——个别面板解析路径段时不做 URL 解码，可能导致播放 404。
        if any(ch in SPECIAL_CRED_CHARS for ch in self.user + self.password) or \
                any(ord(ch) > 127 for ch in self.user + self.password):
            self.risk("CREDENTIAL_SPECIAL_CHARS", "low",
                      "用户名/密码含特殊字符或非 ASCII；客户端已 percent-encode（query 与路径段），"
                      "若该面板不解码路径段 %XX，播放直链可能失败（鉴权接口一般正常）")
        auth = self.fetch("", None)
        self.endpoints["auth"] = auth
        ui = (auth.get("value") or {}).get("user_info") or {}
        si = (auth.get("value") or {}).get("server_info") or {}
        auth_t = type_of(ui.get("auth"))
        self.summary = {
            "base": self.base_redacted,
            "auth": {
                "type": type_of(auth.get("value")),
                "http_status": auth.get("status"),
                "auth_field_type": auth_t,
                "auth_field_value": ui.get("auth") if auth_t in ("int", "str", "bool", "null") else None,
                "status": ui.get("status"),
                "exp_date_type": type_of(ui.get("exp_date")) if "exp_date" in ui else "missing",
                "allowed_output_formats": ui.get("allowed_output_formats"),
                "server_software": si.get("server_software") or si.get("server_software_version"),
                "server_protocol": si.get("server_protocol"),
            },
        }
        if auth_t != "int":
            self.risk("AUTH_TYPE_DRIFT", "low",
                      f"user_info.auth 类型为 {auth_t}（值={ui.get('auth')}）；"
                      "客户端已兼容字符串 \"0\"/\"false\"/bool（2026-12-26）")
        aof = ui.get("allowed_output_formats")
        # 客户端已按 allowed_output_formats 选直播扩展名（2026-12-26 #8）：ts 优先，其次 m3u8，其余回退配置。
        if isinstance(aof, list):
            norm = [str(x).strip().lstrip(".").lower() for x in aof]
            playable = [x for x in norm if x in ("ts", "m3u8")]
            if not norm:
                self.risk("ALLOWED_FORMATS_EMPTY", "low",
                          "allowed_output_formats 为空数组；客户端回退配置 live_ext（默认 ts）")
            elif not playable:
                self.risk("ALLOWED_FORMATS", "high",
                          f"allowed_output_formats={aof} 不含 ts/m3u8；客户端回退配置 ts 可能 403")
            elif "ts" not in playable:
                self.risk("LIVE_M3U8_ONLY", "low",
                          f"allowed_output_formats={aof} 仅 m3u8；客户端直播直链已改用 .m3u8（2026-12-26 #8）")

        # 分类与三类列表
        lists = {}
        for action, key in [
            ("get_live_categories", "live_categories"),
            ("get_vod_categories", "vod_categories"),
            ("get_series_categories", "series_categories"),
            ("get_live_streams", "live_streams"),
            ("get_vod_streams", "vod_streams"),
            ("get_series", "series"),
        ]:
            r = self.fetch(action)
            self.endpoints[action] = r
            val = r.get("value")
            arr = None
            if isinstance(val, dict):
                for path in (["list"], ["data", "list"], ["data", "items"]):
                    cur = val
                    ok = True
                    for k in path:
                        if isinstance(cur, dict) and k in cur:
                            cur = cur[k]
                        else:
                            ok = False
                            break
                    if ok and isinstance(cur, list):
                        arr = cur
                        break
            elif isinstance(val, list):
                arr = val
            lists[key] = arr or []
            r["top_type"] = type_of(val)
            r["items"] = len(lists[key])

        for key, fields in [
            ("live_streams", ["stream_id", "name", "category_id", "container_extension", "direct_source", "epg_channel_id"]),
            ("vod_streams", ["stream_id", "name", "category_id", "container_extension", "direct_source"]),
            ("series", ["series_id", "name", "category_id", "cover"]),
        ]:
            self.summary[key] = {"count": len(lists[key]), "fields": field_types(lists[key], fields)}

        # 真实差异判定
        for key in ("live_streams", "vod_streams"):
            ft = self.summary[key]["fields"]
            for fld in ("stream_id", "category_id"):
                ts = ft[fld]["types"]
                non_std = [k for k in ts if k not in ("int", "str")]
                if non_std or ("int" in ts and "str" in ts):
                    self.risk("ID_TYPE_DRIFT", "low", f"{key}.{fld} 类型分布={ts}（jstr 已兼容数字/字符串）")
            ds = [r.get("direct_source") for r in lists[key] if isinstance(r, dict) and r.get("direct_source")]
            if ds:
                def _ds_public(x):
                    if not isinstance(x, str):
                        return False
                    p = urllib.parse.urlparse(x.strip())
                    if p.scheme not in ("http", "https") or not p.hostname:
                        return False
                    h = p.hostname.lower()
                    if h == "localhost" or h.endswith((".local", ".internal")):
                        return False
                    try:
                        ip = ipaddress.ip_address(h)
                        if ip.is_private or ip.is_loopback or ip.is_link_local or ip.is_reserved:
                            return False
                    except ValueError:
                        pass
                    return True
                good = sum(1 for x in ds if _ds_public(x))
                bad = len(ds) - good
                self.risk("DIRECT_SOURCE_MIXED", "medium" if bad else "low",
                          f"{key} 有 {len(ds)}/{len(lists[key])} 条 direct_source 非空："
                          f"公网直用 {good} 条，内网/非 http {bad} 条"
                          "（后者被客户端忽略并回退自拼直链）")
            if key == "live_streams":
                formats = collections.Counter(type_of(r.get("container_extension"))
                                              for r in lists[key] if isinstance(r, dict))
                self.summary[key]["container_extension_types"] = dict(formats)
            else:
                exts = collections.Counter(str(r.get("container_extension"))
                                           for r in lists[key] if isinstance(r, dict))
                self.summary[key]["container_extension_dist"] = dict(exts.most_common(8))
                if "None" in exts or "" in exts:
                    self.risk("VOD_EXT_MISSING", "medium",
                              f"vod_streams 中 {exts.get('None', 0) + exts.get('', 0)} 条缺 container_extension；"
                              "客户端回退固定 mkv，可能与真实文件不符")

        # 详情接口：取首条真实 id
        ser_id = next((r.get("series_id") for r in lists["series"] if isinstance(r, dict) and r.get("series_id")), None)
        vod_id = next((r.get("stream_id") for r in lists["vod_streams"] if isinstance(r, dict) and r.get("stream_id")), None)
        if ser_id is not None:
            r = self.fetch("get_series_info", [("series_id", str(ser_id))])
            self.endpoints["get_series_info"] = r
            v = r.get("value")
            eps = v.get("episodes") if isinstance(v, dict) else None
            ep_type = type_of(eps)
            self.summary["get_series_info"] = {
                "sample_id": str(ser_id), "top_type": type_of(v), "episodes_type": ep_type,
                "seasons_type": type_of(v.get("seasons")) if isinstance(v, dict) else "missing",
                "info_type": type_of(v.get("info")) if isinstance(v, dict) else "missing",
            }
            if ep_type not in ("object", "array", "missing", "null"):
                self.risk("EPISODES_UNSUPPORTED", "high",
                          f"get_series_info.episodes 为 {ep_type}；客户端只支持季号 map 与季数组")
            elif ep_type in ("object", "array"):
                if ep_type == "object":
                    ep_rows = [e for arr in eps.values() if isinstance(arr, list) for e in arr]
                    keys = list(eps.keys())
                    zeros = [k for k in keys if str(k) == "0"]
                    odd = [k for k in keys if not str(k).isdigit()]
                    self.summary["get_series_info"]["season_keys"] = keys[:20]
                    if zeros:
                        self.risk("SEASON_ZERO_INFO", "low",
                                  'episodes 含 "0" 季（Specials）；客户端已保留为第 0 季')
                    if odd:
                        self.risk("SEASON_KEY_NONNUMERIC_INFO", "low",
                                  f"季键含非数字 {odd[:5]}；客户端用集内 season 兜底，仍无则第 0 季")
                else:
                    ep_rows = []
                    for item in eps:
                        if isinstance(item, list):
                            ep_rows.extend(e for e in item if isinstance(e, dict))
                        elif isinstance(item, dict):
                            ep_rows.append(item)
                    self.summary["get_series_info"]["season_keys"] = f"array[{len(eps)}]"
                self.summary["get_series_info"]["episode_count"] = len(ep_rows)
                self.summary["get_series_info"]["episode_fields"] = field_types(
                    ep_rows, ["id", "episode_num", "title", "container_extension", "info"])
                exts = collections.Counter(str(e.get("container_extension"))
                                           for e in ep_rows if isinstance(e, dict))
                self.summary["get_series_info"]["container_extension_dist"] = dict(exts.most_common(8))
                missing_ext = exts.get("None", 0) + exts.get("", 0)
                if missing_ext:
                    self.risk("SERIES_EXT_MISSING", "medium",
                              f"{missing_ext}/{len(ep_rows)} 集缺 container_extension；"
                              "客户端回退默认 .mkv，若真实文件非 mkv 可能 404")
                infos = [type_of(e.get("info")) for e in ep_rows if isinstance(e, dict)]
                if any(t not in ("object", "missing", "null") for t in infos):
                    self.risk("EPISODE_INFO_TYPE_DRIFT", "low",
                              f"单集 info 类型分布={dict(collections.Counter(infos))}")

        if vod_id is not None:
            r = self.fetch("get_vod_info", [("vod_id", str(vod_id))])
            self.endpoints["get_vod_info"] = r
            v = r.get("value")
            self.summary["get_vod_info"] = {
                "sample_id": str(vod_id), "top_type": type_of(v),
                "info_type": type_of(v.get("info")) if isinstance(v, dict) else "missing",
                "movie_data_type": type_of(v.get("movie_data")) if isinstance(v, dict) else "missing",
            }
            info = v.get("info") if isinstance(v, dict) else None
            if isinstance(info, dict):
                self.summary["get_vod_info"]["info_fields"] = field_types(
                    [info], ["name", "plot", "year", "cover", "movie_image", "genre", "rating"])
                if type_of(info.get("genre")) not in ("str", "missing", "null"):
                    self.risk("META_FIELD_TYPE_DRIFT", "low",
                              f"get_vod_info.info.genre 为 {type_of(info.get('genre'))}；"
                              "jopt/jstr 已数字/字符串兼容")

        # 汇总去重
        seen = set()
        uniq = []
        for x in self.risks:
            if x["code"] not in seen:
                seen.add(x["code"])
                uniq.append(x)
        return {
            "at": time.strftime("%Y-%m-%d %H:%M:%S"),
            "client_baseline": "FluxHub 0.6.96 (s4_sources.rs::XtreamSource + net_transport.rs::WinHttpTransport)",
            "summary": self.summary,
            "endpoints": {k: {kk: vv for kk, vv in v.items() if kk != "value"} for k, v in self.endpoints.items()},
            "risks": uniq,
        }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default=os.environ.get("XTREAM_BASE", ""))
    ap.add_argument("--user", default=os.environ.get("XTREAM_USER", ""))
    ap.add_argument("--pass", dest="password", default=os.environ.get("XTREAM_PASS", ""))
    ap.add_argument("--timeout", type=int, default=25)
    ap.add_argument("--insecure", action="store_true")
    ap.add_argument("--out", default="")
    a = ap.parse_args()
    if not (a.base and a.user and a.password):
        ap.error("需要 base/user/pass（建议用 XTREAM_BASE / XTREAM_USER / XTREAM_PASS 环境变量）")
    report = Probe(a.base, a.user, a.password, a.timeout, a.insecure).run()
    text = json.dumps(report, ensure_ascii=False, indent=2)
    if a.out:
        with open(a.out, "w", encoding="utf-8", newline="\n") as f:
            f.write(text + "\n")
        print(f"report saved: {a.out}")
    s = report["summary"]
    print(f"base={s['base']} auth={s['auth']}")
    for k in ("live_streams", "vod_streams", "series"):
        print(f"  {k}: {s.get(k, {}).get('count')} items")
    print(f"risks: {len(report['risks'])}")
    for r in report["risks"]:
        print(f"  [{r['severity']}] {r['code']}: {r['detail']}")


if __name__ == "__main__":
    main()
