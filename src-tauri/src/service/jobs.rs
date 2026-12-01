//! 后台作业通道：创建 / 暂停 / 继续 / 取消 / 列表 / 详情 / 清理。

use serde_json::Value;

use crate::state::AppState;

use super::{arg, as_error};

pub fn dispatch(state: &AppState, channel: &str, args: &[Value]) -> Option<Result<Value, String>> {
    let result = match channel {
        "job:create" => match (state.db(), state.root_db(), state.http()) {
            (Ok(db), Ok(settings_db), Ok(client)) => {
                state.jobs.create(
                    db,
                    &arg(args, 0),
                    state.data_dir(),
                    settings_db,
                    client,
                    state.threat_feeds.clone(),
                    std::sync::Arc::new(state.threat_settings()),
                )
            }
            (Err(err), _, _) | (_, Err(err), _) | (_, _, Err(err)) => Err(err),
        },
        "job:pause" => {
            let id = arg(args, 0);
            match (id.as_str(), state.db()) {
                (Some(id), Ok(db)) => state.jobs.pause(&db, id),
                (None, _) => Ok(as_error("缺少任务 ID")),
                (_, Err(err)) => Err(err),
            }
        }
        "job:resume" => {
            let id = arg(args, 0);
            match (id.as_str(), state.db(), state.root_db(), state.http()) {
                (Some(id), Ok(db), Ok(settings_db), Ok(client)) => {
                    state.jobs.resume(
                        db,
                        id,
                        state.data_dir(),
                        settings_db,
                        client,
                        state.threat_feeds.clone(),
                        std::sync::Arc::new(state.threat_settings()),
                    )
                }
                (None, _, _, _) => Ok(as_error("缺少任务 ID")),
                (Some(_), Err(err), _, _) | (Some(_), _, Err(err), _) | (Some(_), _, _, Err(err)) => {
                    Err(err)
                }
            }
        }
        "job:cancel" => {
            let id = arg(args, 0);
            match (id.as_str(), state.db()) {
                (Some(id), Ok(db)) => state.jobs.cancel(&db, id),
                (None, _) => Ok(as_error("缺少任务 ID")),
                (_, Err(err)) => Err(err),
            }
        }
        "job:list" => match state.db() {
            Ok(db) => state.jobs.list(&db),
            Err(err) => Err(err),
        },
        "job:logs" => {
            let id = arg(args, 0);
            match (id.as_str(), state.db()) {
                (Some(id), Ok(db)) => state.jobs.logs(&db, id),
                (None, _) => Ok(as_error("缺少任务 ID")),
                (_, Err(err)) => Err(err),
            }
        }
        "job:clear" => match state.db() {
            Ok(db) => state.jobs.clear(&db),
            Err(err) => Err(err),
        },
        _ => return None,
    };
    Some(result)
}
