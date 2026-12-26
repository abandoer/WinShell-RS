"""Fixture helpers for the #196 Windows notification hidden-desktop probe.

Uses only the small subset of WPN's SQLite schema that WinShell reads.
"""
import argparse
import os
import sqlite3
import time
from xml.sax.saxutils import escape

FILETIME_EPOCH = 116444736000000000


def filetime(unix_ms):
    return int(unix_ms * 10000) + FILETIME_EPOCH


def toast_xml(title, body, launch="", activation="foreground", duration="short", header=""):
    header_xml = (
        f'<header id="h" title="{escape(header)}" arguments="" activationType="protocol"/>'
        if header
        else ""
    )
    launch_attr = f' launch="{escape(launch)}"' if launch else ""
    body_xml = f"<text>{escape(title)}</text><text>{escape(body)}</text>"
    if not body:
        body_xml = f"<text>{escape(title)}</text>"
    return (
        f'<toast{launch_attr} activationType="{escape(activation)}" duration="{escape(duration)}">'
        f'<visual><binding template="ToastGeneric">{body_xml}</binding></visual>'
        f"{header_xml}</toast>"
    )


def connect(path):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    return sqlite3.connect(path)


def ensure_handler(con, aumid):
    row = con.execute(
        "SELECT RecordId FROM NotificationHandler WHERE PrimaryId=? ORDER BY RecordId LIMIT 1",
        (aumid,),
    ).fetchone()
    if row:
        record_id = row[0]
    else:
        record_id = con.execute(
            "SELECT COALESCE(MAX(RecordId), 0) + 1 FROM NotificationHandler"
        ).fetchone()[0]
        con.execute(
            "INSERT INTO NotificationHandler(RecordId, PrimaryId, HandlerType, ParentId) "
            "VALUES(?, ?, 'wpn', '')",
            (record_id, aumid),
        )
    for key in ("s:toast", "s:banner"):
        con.execute(
            "INSERT OR REPLACE INTO HandlerSettings(SettingKey, HandlerId, Value) VALUES(?, ?, 1)",
            (key, record_id),
        )
    return record_id


def insert_notification(path, row_id, aumid, title, body, launch, activation,
                        duration, header, arrival_unix_ms, expiry_unix_ms, order):
    con = connect(path)
    handler_id = ensure_handler(con, aumid)
    payload = toast_xml(title, body, launch, activation, duration, header).encode("utf-8")
    con.execute(
        'INSERT OR REPLACE INTO Notification(Id, Type, HandlerId, Payload, PayloadType, '
        '"Order", ArrivalTime, ExpiryTime, Tag, "Group") VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?)',
        (
            row_id,
            "toast",
            handler_id,
            payload,
            "Xml",
            order,
            filetime(arrival_unix_ms),
            filetime(expiry_unix_ms),
            f"tag-{row_id}",
            "group-fixture",
        ),
    )
    con.commit()
    con.close()


def init(path):
    if os.path.exists(path):
        os.remove(path)
    con = connect(path)
    con.executescript(
        """
        CREATE TABLE NotificationHandler (
            RecordId INTEGER PRIMARY KEY,
            PrimaryId TEXT,
            HandlerType TEXT,
            ParentId TEXT
        );
        CREATE TABLE HandlerSettings (
            SettingKey TEXT,
            HandlerId INTEGER,
            Value INTEGER,
            PRIMARY KEY(SettingKey, HandlerId)
        );
        CREATE TABLE Notification (
            Id INTEGER PRIMARY KEY,
            Type TEXT,
            HandlerId INTEGER,
            Payload BLOB,
            PayloadType TEXT,
            "Order" INTEGER,
            ArrivalTime INTEGER,
            ExpiryTime INTEGER,
            Tag TEXT,
            "Group" TEXT
        );
        """
    )
    con.commit()
    con.close()
    now_ms = int(time.time() * 1000)
    history = [
        (
            1001,
            "WorkBuddy.WorkBuddyAI",
            "历史任务通知",
            "启动前已存在的 WorkBuddy 通知，只应出现在通知中心",
            "workbuddy-ai://history",
            "protocol",
            "short",
            "",
            now_ms - 600_000,
            1,
        ),
        (
            1000,
            "Windows.Defender.SecurityCenter",
            "病毒防护历史通知",
            "Windows 安全中心在启动前留下的通知",
            "",
            "background",
            "short",
            "Windows 安全中心",
            now_ms - 1_200_000,
            2,
        ),
        (
            999,
            "WinShell.LegacyTest",
            "旧版模板历史通知",
            "ToastText02 兼容验证",
            "",
            "foreground",
            "short",
            "",
            now_ms - 1_800_000,
            3,
        ),
    ]
    for row_id, aumid, title, body, launch, activation, duration, header, arrival, order in history:
        # insert_notification opens its own connection per row; schema already committed.
        insert_notification(
            path, row_id, aumid, title, body, launch, activation, duration,
            header, arrival, now_ms + 3 * 24 * 3600 * 1000, order,
        )


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--db", required=True)
    parser.add_argument("--init", action="store_true")
    parser.add_argument("--insert", action="store_true")
    parser.add_argument("--id", type=int, default=1002)
    parser.add_argument("--aumid", default="WorkBuddy.WorkBuddyAI")
    parser.add_argument("--title", default="任务已完成")
    parser.add_argument("--body", default="Windows 原生 Toast 已接入 WinShell 通知中心")
    parser.add_argument("--launch", default="")
    parser.add_argument("--activation", default="protocol")
    parser.add_argument("--duration", default="short")
    parser.add_argument("--header", default="")
    parser.add_argument("--order", type=int, default=100)
    parser.add_argument("--arrival-offset-ms", type=int, default=0)
    args = parser.parse_args()
    if args.init:
        init(args.db)
    if args.insert:
        now_ms = int(time.time() * 1000) + args.arrival_offset_ms
        insert_notification(
            args.db, args.id, args.aumid, args.title, args.body, args.launch,
            args.activation, args.duration, args.header, now_ms,
            now_ms + 3 * 24 * 3600 * 1000, args.order,
        )
    print(f"fixture ok db={args.db} init={args.init} insert={args.insert} id={args.id}")


if __name__ == "__main__":
    main()