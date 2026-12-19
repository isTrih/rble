//! File work runs separately from the voice runtime. Only list responses and small,
//! coalesced progress updates return to the UI. No byte streams cross the FFI.
use super::{Emit, Update};
use rble_core::{
    Error, Result, Session,
    files::{ChannelFile, FilePage, Progress, Transfer},
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tokio::{
    sync::{mpsc, watch},
    task::JoinSet,
};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FileAction {
    List {
        instance: Option<String>,
        before: Option<i64>,
    },
    Upload {
        instance: String,
        name: String,
        path: PathBuf,
    },
    Download {
        instance: String,
        id: i64,
        path: PathBuf,
    },
    Remove {
        instance: String,
        id: i64,
    },
    Cancel,
}
#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FileEvent {
    Listed {
        request: u32,
        page: Option<Box<FilePage>>,
    },
    Progress {
        request: u32,
        #[serde(flatten)]
        state: Progress,
    },
    Finished {
        request: u32,
        success: bool,
        cancelled: bool,
    },
    Changed {
        channel: u32,
    },
}
fn send(emit: &Emit, event: FileEvent) {
    emit(Update::Files { event })
}

pub(super) fn refused(request: u32, action: &FileAction, emit: &Emit) {
    match action {
        FileAction::List { .. } => send(
            emit,
            FileEvent::Listed {
                request,
                page: None,
            },
        ),
        FileAction::Cancel => return,
        _ => send(
            emit,
            FileEvent::Finished {
                request,
                success: false,
                cancelled: false,
            },
        ),
    }
    emit(Update::Failure {
        message: "文件列表已更新或有任务正在进行，请刷新后重试。",
    })
}

struct Active {
    request: u32,
    task: Transfer,
}
impl Drop for Active {
    fn drop(&mut self) {
        self.task.cancel();
    }
}

enum Work {
    Upload(String, String, PathBuf),
    Download(ChannelFile, PathBuf),
    Remove(i64),
}
fn selected(action: FileAction, page: &FilePage) -> Option<Work> {
    let dir = page.current.as_ref()?;
    match action {
        FileAction::Upload {
            instance,
            name,
            path,
        } if dir.instance == instance && dir.can_upload => Some(Work::Upload(instance, name, path)),
        FileAction::Download { instance, id, path } if dir.instance == instance => {
            let file = page.files.iter().find(|f| f.id == id)?;
            Some(Work::Download(file.clone(), path))
        }
        FileAction::Remove { instance, id }
            if dir.instance == instance
                && page.files.iter().any(|f| f.id == id && f.can_delete) =>
        {
            Some(Work::Remove(id))
        }
        _ => None,
    }
}

async fn execute(session: Session, work: Work, task: Transfer) -> Result<()> {
    match work {
        Work::Upload(key, name, path) => session
            .upload_file(&key, &name, &path, &task)
            .await
            .map(|_| ()),
        Work::Download(file, path) => session.download_file(&file, path, &task).await,
        Work::Remove(id) => session.delete_file(id).await,
    }
}
fn failure(emit: &Emit, error: &Error) {
    let message = match error {
        Error::Cache => "无法保存，请选择空闲的文件名并检查磁盘空间。",
        Error::Api(404, _) => "文件或目录已移除，或你已无权访问。",
        Error::Api(_, s) if s == "invalid_file_name" => {
            "请修改文件名，去掉路径、控制字符或系统保留名称。"
        }
        Error::Protocol => "文件无效或校验失败。请选择 1 字节至 256 MiB 的普通文件。",
        _ => return emit(Update::failure(error)),
    };
    emit(Update::Failure { message })
}

pub(super) async fn run(
    session: &Session,
    mut actions: mpsc::Receiver<(u32, FileAction)>,
    emit: &Emit,
) -> Result<()> {
    let (post, mut progress) = watch::channel(None);
    let mut work = JoinSet::new();
    let mut listing = JoinSet::new();
    let mut active: Option<Active> = None;
    let mut page = None;
    loop {
        tokio::select! {
            Some((request,action))=actions.recv()=>{
                match action{
                    FileAction::Cancel=>{
                        if let Some(a)=&active && a.request==request{a.task.cancel()}
                    }
                    FileAction::List{instance,before}=>{
                        listing=JoinSet::new();
                        let session=session.clone();
                        listing.spawn(async move{(request,session.files(instance.as_deref(),before).await)});
                    }
                    op=>{
                        if active.is_some(){
                            refused(request,&op,emit);continue
                        }
                        let Some(op)=page.as_ref().and_then(|p|selected(op,p))else{
                            send(emit,FileEvent::Finished{request,success:false,cancelled:false});
                            emit(Update::Failure{message:"请刷新文件列表后再试。"});
                            continue
                        };
                        let post=post.clone();
                        let task=Transfer::new(move|state|{post.send_replace(Some((request,state)));});
                        active=Some(Active{request,task:task.clone()});
                        let session=session.clone();
                        // This executor exists only for the duration of a single task.
                        // It cannot occupy either the control or the UDP runtime.
                        work.spawn_blocking(move||{
                            tokio::runtime::Builder::new_current_thread().enable_all().max_blocking_threads(2)
                                .thread_name("rble-file-io").build()?.block_on(execute(session,op,task))
                        });
                    }
                }
            }
            Some(result)=listing.join_next(),if !listing.is_empty()=>{
                let (request,result)=result.map_err(|_|Error::Cache)?;
                if let Err(e)=&result{
                    if matches!(e,Error::Revoked){return Err(Error::Revoked)}
                    failure(emit,e);
                }
                page=result.ok();
                send(emit,FileEvent::Listed{request,page:page.clone().map(Box::new)})
            }
            changed=progress.changed()=>{
                if changed.is_ok() && let Some((request,state))=*progress.borrow_and_update()
                    && active.as_ref().is_some_and(|a|a.request==request){
                    send(emit,FileEvent::Progress{request,state})
                }
            }
            Some(result)=work.join_next(),if !work.is_empty()=>{
                let Some(job)=active.take() else{continue};
                let result=result.unwrap_or(Err(Error::Cache));
                let cancelled=result.is_err() && job.task.is_cancelled();
                if let Err(e)=&result && !cancelled {
                    if matches!(e,Error::Revoked){return Err(Error::Revoked)}
                    failure(emit,e);
                }
                send(emit,FileEvent::Finished{request:job.request,success:result.is_ok(),cancelled})
            }
        }
    }
}
