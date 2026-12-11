//! Read-only TEFManager FileProvider protocol. Local references expire after
//! each request. Only the resolver and URI are shared across attached threads.

use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JObject, JString, JValue},
};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read},
    os::fd::FromRawFd,
    path::{Component, Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub(super) struct Storage {
    pub(super) root: PathBuf,
    provider: Option<Provider>,
}

struct Provider {
    vm: JavaVM,
    resolver: GlobalRef,
    uri: GlobalRef,
}

fn with_env<T>(vm: &JavaVM, action: impl FnOnce(&mut JNIEnv) -> Result<T>) -> Result<T> {
    let mut env = vm.attach_current_thread()?;
    if env.exception_check()? {
        return Err("Host JVM already has a pending exception".into());
    }
    let result = env.with_local_frame(32, action);
    if env.exception_check()? {
        // Keep exceptions thrown by this request out of Unity's JNI calls.
        env.exception_clear()?;
        return Err("TEFManager JNI request raised an exception".into());
    }
    result
}

impl Storage {
    pub(super) fn discover(vm: JavaVM) -> Result<Self> {
        let storage = with_env(&vm, |env| {
            let app = env
                .call_static_method(
                    "android/app/ActivityThread",
                    "currentApplication",
                    "()Landroid/app/Application;",
                    &[],
                )?
                .l()?;
            let dir = env
                .call_method(&app, "getFilesDir", "()Ljava/io/File;", &[])?
                .l()?;
            let path = env
                .call_method(dir, "getAbsolutePath", "()Ljava/lang/String;", &[])?
                .l()?;
            let files_dir: String = env.get_string(&JString::from(path))?.into();
            // The in-process launcher deletes this file as soon as System.load returns.
            let config = Path::new(&files_dir).join("tefkernel_working_dir");
            match File::open(config) {
                Ok(file) => {
                    let mut line = String::new();
                    BufReader::new(file.take(4096)).read_line(&mut line)?;
                    if line.len() == 4096 {
                        return Err("Manager directory path too long".into());
                    }
                    let root = PathBuf::from(line.trim_end_matches(['\n', '\r']));
                    Ok(Self {
                        root,
                        provider: None,
                    })
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let provider = Provider::new(env, &app)?;
                    let root = provider.root(env)?;
                    Ok(Self {
                        root,
                        provider: Some(provider),
                    })
                }
                Err(error) => Err(error.into()),
            }
        })?;
        if !storage.root.is_absolute()
            || storage.root.parent().is_none()
            || storage.root.components().any(|c| c == Component::ParentDir)
            || storage.root.as_os_str().as_encoded_bytes().contains(&0)
        {
            return Err("Invalid Manager working directory".into());
        }
        Ok(storage)
    }
}

/// Open a Manager file for the kernel. Never redirect unrelated game I/O.
pub(crate) fn open(path: &Path) -> io::Result<File> {
    let Some(Storage {
        root,
        provider: Some(provider),
    }) = super::STORAGE.get()
    else {
        return File::open(path);
    };
    if !path.starts_with(root)
        || path.components().any(|c| c == Component::ParentDir)
        || path.as_os_str().as_encoded_bytes().contains(&0)
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let path = path.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    with_env(&provider.vm, |env| provider.open(env, path)).map_err(|error| {
        // Keep ENOENT distinct from permission or transport errors for enables.txt.
        match error.downcast::<io::Error>() {
            Ok(error) => *error,
            Err(error) => io::Error::other(error),
        }
    })
}

impl Provider {
    fn new(env: &mut JNIEnv, app: &JObject) -> Result<Self> {
        let resolver = env
            .call_method(
                app,
                "getContentResolver",
                "()Landroid/content/ContentResolver;",
                &[],
            )?
            .l()?;
        let name = env.new_string("content://eternal.future.tefkernel.fileprovider")?;
        let uri = env
            .call_static_method(
                "android/net/Uri",
                "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&name)],
            )?
            .l()?;
        Ok(Self {
            vm: env.get_java_vm()?,
            resolver: env.new_global_ref(resolver)?,
            uri: env.new_global_ref(uri)?,
        })
    }

    fn call<'a>(
        &self,
        env: &mut JNIEnv<'a>,
        method: &str,
        extras: &JObject,
    ) -> Result<JObject<'a>> {
        let method = env.new_string(method)?;
        let reply = env.call_method(
            self.resolver.as_obj(), "call",
            "(Landroid/net/Uri;Ljava/lang/String;Ljava/lang/String;Landroid/os/Bundle;)Landroid/os/Bundle;",
            &[
                JValue::Object(self.uri.as_obj()),
                JValue::Object(&method),
                JValue::Object(&JObject::null()),
                JValue::Object(extras),
            ],
        )?.l()?;
        let success = env.new_string("success")?;
        if !env
            .call_method(
                &reply,
                "getBoolean",
                "(Ljava/lang/String;)Z",
                &[JValue::Object(&success)],
            )?
            .z()?
        {
            let key = env.new_string("errno")?;
            let errno = env
                .call_method(
                    &reply,
                    "getInt",
                    "(Ljava/lang/String;)I",
                    &[JValue::Object(&key)],
                )?
                .i()?;
            // FileProvider.kt uses negative Linux errno values for open failures.
            return Err(io::Error::from_raw_os_error(
                errno.checked_neg().filter(|n| *n > 0).unwrap_or(libc::EIO),
            )
            .into());
        }
        Ok(reply)
    }

    fn root(&self, env: &mut JNIEnv) -> Result<PathBuf> {
        let reply = self.call(env, "getExternalDir", &JObject::null())?;
        let key = env.new_string("dir_path")?;
        let path = env
            .call_method(
                reply,
                "getString",
                "(Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&key)],
            )?
            .l()?;
        let path: String = env.get_string(&JString::from(path))?.into();
        Ok(PathBuf::from(path))
    }

    fn open(&self, env: &mut JNIEnv, path: &str) -> Result<File> {
        let extras = env.new_object("android/os/Bundle", "()V", &[])?;
        for (key, value) in [("path", path), ("mode", "r")] {
            let key = env.new_string(key)?;
            let value = env.new_string(value)?;
            env.call_method(
                &extras,
                "putString",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&key), JValue::Object(&value)],
            )?;
        }
        let reply = self.call(env, "open", &extras)?;
        let key = env.new_string("fd")?;
        let parcel = env
            .call_method(
                reply,
                "getParcelable",
                "(Ljava/lang/String;)Landroid/os/Parcelable;",
                &[JValue::Object(&key)],
            )?
            .l()?;
        let fd = env.call_method(parcel, "detachFd", "()I", &[])?.i()?;
        if fd < 0 {
            return Err("FileProvider returned an invalid descriptor".into());
        }
        // SAFETY: detachFd transfers ownership from ParcelFileDescriptor to this
        // thread. File is now the only owner and closes the descriptor on drop.
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}
