"""What the translator does with each systemd directive. A directive that is in none of these tables is reported as
unknown, so a new systemd release cannot add semantics that get lost without a word."""

# Refused: ignoring one of these changes what the service does or what it can reach, so the unit does not start.
REFUSED = {
    "Service": {
        "RootImage", "RootImageOptions", "RootHash", "RootHashSignature", "RootVerity", "RootEphemeral", "MountImages",
        "ExtensionImages", "ExtensionDirectories", "NetworkNamespacePath", "UserNamespacePath", "IPCNamespacePath",
        "LoadCredentialEncrypted", "SetCredentialEncrypted", "SELinuxContext", "SmackProcessLabel", "OpenFile",
        "USBFunctionDescriptors", "USBFunctionStrings", "RootMStack", "DelegateNamespaces", "BPFProgram",
        "NUMAPolicy", "NUMAMask", "RefreshOnReload",
    },
    "Socket": {
        "ListenMessageQueue", "ListenUSBFunction", "BindToDevice", "SocketProtocol", "MessageQueueMaxMessages",
        "MessageQueueMessageSize", "ExecStartPre", "ExecStartPost", "ExecStopPre", "ExecStopPost", "SELinuxContextFromNet",
        "SmackLabel", "SmackLabelIPIn", "SmackLabelIPOut",
    },
    "Timer": {"OnClockChange", "OnTimezoneChange", "WakeSystem"},
    "Path": set(), "Mount": {"ForceUnmount"}, "Swap": set(), "Unit": {"JoinsNamespaceOf"}, "Automount": set(),
}

# Protections that are not applied. The service runs with more access than under systemd.
HARDENING = {
    "SystemCallFilter", "SystemCallErrorNumber", "SystemCallArchitectures", "SystemCallLog", "RestrictAddressFamilies",
    "RestrictNamespaces", "RestrictRealtime", "RestrictSUIDSGID", "LockPersonality", "ProtectProc", "ProcSubset",
    "PrivateUsers", "PrivateIPC", "PrivatePIDs", "PrivateBPF", "ProtectHostname", "DeviceAllow", "DevicePolicy", "IPAddressDeny",
    "IPAddressAllow", "IPIngressFilterPath", "IPEgressFilterPath", "RestrictFileSystems", "RestrictNetworkInterfaces",
    "SocketBindAllow", "SocketBindDeny", "NoExecPaths", "ExecPaths", "KeyringMode", "RemoveIPC",
    "BPFDelegateCommands", "BPFDelegateMaps", "BPFDelegatePrograms", "BPFDelegateAttachments", "NFTSet",
    "RestrictFileSystemAccess", "PassSecurity",
}

# Settings that are left out and can change behaviour a little (tuning, logging, rarely used knobs).
DEGRADED = {
    "LogLevelMax", "LogExtraFields", "LogRateLimitIntervalSec", "LogRateLimitBurst", "LogNamespace", "LogFilterPatterns",
    "SyslogFacility", "SyslogLevelPrefix", "Personality", "CPUAffinity", "TimerSlackNSec", "CoredumpFilter", "CoredumpReceive",
    "MemoryKSM", "MemoryTHP", "ManagedOOMSwap", "ManagedOOMMemoryPressure", "ManagedOOMMemoryPressureLimit",
    "ManagedOOMMemoryPressureDurationSec", "ManagedOOMPreference", "OOMPolicy", "IOReadBandwidthMax", "IOWriteBandwidthMax", "IOReadIOPSMax",
    "IOWriteIOPSMax", "IODeviceWeight", "IODeviceLatencyTargetSec", "IOLatencyTargetSec", "StartupCPUWeight",
    "StartupIOWeight", "StartupMemoryMax", "StartupMemoryHigh", "StartupMemoryLow", "StartupMemorySwapMax", "StartupMemoryZSwapMax",
    "StartupAllowedCPUs", "StartupAllowedMemoryNodes", "CPUQuotaPeriodSec", "MemoryZSwapMax", "MemoryZSwapWriteback",
    "RestartSteps", "RestartMaxDelaySec", "RestartRandomizedDelaySec", "RestartMode", "RuntimeRandomizedExtraSec", "ExitType", "DisableControllers", "DefaultMemoryLow",
    "DefaultMemoryMin", "Upholds", "PropagatesReloadTo", "ReloadPropagatedFrom", "PropagatesStopTo", "StopPropagatedFrom", "SuccessAction",
    "FailureAction", "SuccessActionExitStatus", "FailureActionExitStatus", "JobTimeoutSec", "JobRunningTimeoutSec", "JobTimeoutAction",
    "JobTimeoutRebootArgument", "StartLimitAction", "RebootArgument", "SurviveFinalKillSignal", "TTYRows",
    "TTYColumns", "StandardInputText", "StandardInputData", "ReloadLimitIntervalSec", "ReloadLimitBurst", "MemoryPressureThresholdSec",
    # sockets
    "MaxConnectionsPerSource", "TriggerLimitIntervalSec", "TriggerLimitBurst", "PollLimitIntervalSec", "PollLimitBurst",
    "DeferTrigger", "DeferTriggerMaxSec", "SmackLabel", "TCPCongestion", "PipeSize", "Priority", "Mark", "IPTOS", "IPTTL",
    "KeepAliveTimeSec", "KeepAliveIntervalSec", "KeepAliveProbes", "Broadcast", "Transparent", "FlushPending", "PassFileDescriptorsToExec",
    "AcceptFileDescriptors", "TimeoutSec", "PassPIDFD",
    # timers and paths
    "FixedRandomDelay", "RandomizedOffsetSec", "DeferReactivation", "RemainAfterElapse",
    # job engine, login records and other knobs that systemd acts on and we do not
    "OnFailureJobMode", "OnSuccessJobMode", "RootDirectoryStartOnly", "PermissionsStartOnly",
    "UtmpIdentifier", "UtmpMode", "SyslogLevel", "MountFlags", "SetLoginEnvironment", "ConcurrencySoftMax", "ConcurrencyHardMax",
    "MaxConnections", "PassPacketInfo", "Timestamping", "Writable", "DeferAcceptSec", "TimeoutIdleSec",
    "XAttrListen", "XAttrAccept", "XAttrEntryPoint",
    # mounts
    "SloppyOptions", "LazyUnmount", "ReadWriteOnly",
}

# Guards against a mistaken 'systemctl start' or 'stop', on half of the boot units.
NOTED = {"RefuseManualStart", "RefuseManualStop"}

# No effect on what runs: documentation, accounting, job engine hints that dinit has no use for.
IGNORED = {
    "Documentation", "SourcePath", "CPUAccounting", "MemoryAccounting", "TasksAccounting", "IOAccounting", "IPAccounting",
    "BlockIOAccounting", "CPUShares", "BlockIOWeight", "StartupCPUShares", "MemoryLimit", "IgnoreOnIsolate", "AllowIsolate",
    "CollectMode", "GuessMainPID",
    "MemoryPressureWatch", "CPUPressureWatch", "IOPressureWatch", "CPUPressureThresholdSec", "IOPressureThresholdSec", "FileDescriptorStoreMax", "FileDescriptorStorePreserve", "AccuracySec",
    "Description",
}

LIMITS = {
    "LimitCPU": "cpu", "LimitFSIZE": "fsize", "LimitDATA": "data", "LimitSTACK": "stack", "LimitCORE": "core", "LimitRSS": "rss",
    "LimitNOFILE": "nofile", "LimitAS": "as", "LimitNPROC": "nproc", "LimitMEMLOCK": "memlock", "LimitLOCKS": "locks",
    "LimitSIGPENDING": "sigpending", "LimitMSGQUEUE": "msgqueue", "LimitNICE": "nice", "LimitRTPRIO": "rtprio", "LimitRTTIME": "rttime",
}

CGROUP = {
    "MemoryMax": "memory.max", "MemoryHigh": "memory.high", "MemoryLow": "memory.low", "MemoryMin": "memory.min",
    "MemorySwapMax": "memory.swap.max", "TasksMax": "pids.max", "CPUWeight": "cpu.weight", "CPUQuota": "cpu.max",
    "IOWeight": "io.weight", "AllowedCPUs": "cpuset.cpus", "AllowedMemoryNodes": "cpuset.mems",
}

# Handled by translate.py for every unit with an execution environment.
EXEC = {
    "User", "Group", "SupplementaryGroups", "DynamicUser", "WorkingDirectory", "RootDirectory", "Environment", "EnvironmentFile",
    "PassEnvironment", "UnsetEnvironment", "UMask", "Nice", "OOMScoreAdjust", "IOSchedulingClass", "IOSchedulingPriority",
    "CPUSchedulingPolicy", "CPUSchedulingPriority", "CPUSchedulingResetOnFork", "StandardInput", "StandardOutput", "StandardError",
    "SyslogIdentifier", "TTYPath", "TTYReset", "TTYVHangup", "TTYVTDisallocate", "PAMName", "CapabilityBoundingSet",
    "AmbientCapabilities", "SecureBits", "NoNewPrivileges", "ProtectSystem", "ProtectHome", "PrivateTmp", "PrivateDevices", "PrivateNetwork",
    "PrivateMounts", "ReadWritePaths", "ReadOnlyPaths", "InaccessiblePaths", "BindPaths", "BindReadOnlyPaths", "TemporaryFileSystem",
    "ProtectKernelTunables", "ProtectKernelModules", "ProtectKernelLogs", "ProtectControlGroups", "ProtectClock", "MemoryDenyWriteExecute",
    "RuntimeDirectory", "RuntimeDirectoryMode", "RuntimeDirectoryPreserve", "StateDirectory", "StateDirectoryMode", "CacheDirectory",
    "CacheDirectoryMode", "LogsDirectory", "LogsDirectoryMode", "ConfigurationDirectory", "ConfigurationDirectoryMode", "IgnoreSIGPIPE",
    "LoadCredential", "ImportCredential", "SetCredential", "AppArmorProfile", "Slice", "Delegate", "DelegateSubgroup", "KillMode", "KillSignal",
    "RestartKillSignal", "FinalKillSignal", "WatchdogSignal", "SendSIGHUP", "SendSIGKILL", "MountAPIVFS", "ReadWriteDirectories",
    "ReadOnlyDirectories", "InaccessibleDirectories", *LIMITS, *CGROUP,
}
UNIT = {
    "After", "Before", "Requires", "Requisite", "Wants", "BindsTo", "PartOf", "Conflicts", "OnFailure", "OnSuccess",
    "DefaultDependencies", "RequiresMountsFor", "WantsMountsFor", "StartLimitIntervalSec", "StartLimitInterval",
    "StartLimitBurst", "StopWhenUnneeded",
}
SERVICE = {
    "Type", "RemainAfterExit", "PIDFile", "BusName", "ExecStart", "ExecStartPre", "ExecStartPost", "ExecCondition", "ExecReload",
    "ExecReloadPost", "ExecStop", "ExecStopPost", "RestartSec", "TimeoutStartSec", "TimeoutStopSec", "TimeoutAbortSec", "TimeoutSec", "RuntimeMaxSec",
    "TimeoutStartFailureMode", "TimeoutStopFailureMode", "WatchdogSec", "Restart", "SuccessExitStatus", "RestartPreventExitStatus", "RestartForceExitStatus", "NotifyAccess", "Sockets",
    "ReloadSignal", "StartLimitInterval", "StartLimitBurst", "NonBlocking",
}
SOCKET = {
    "ListenStream", "ListenDatagram", "ListenSequentialPacket", "ListenFIFO", "ListenSpecial", "ListenNetlink", "Accept", "Service",
    "SocketMode", "SocketUser", "SocketGroup", "Symlinks", "Backlog", "PassCredentials", "ReceiveBuffer", "SendBuffer",
    "ReusePort", "FreeBind", "NoDelay", "KeepAlive", "BindIPv6Only", "RemoveOnStop", "FileDescriptorName", "DirectoryMode",
}
TIMER = {"OnActiveSec", "OnBootSec", "OnStartupSec", "OnUnitActiveSec", "OnUnitInactiveSec", "OnCalendar", "Persistent",
         "RandomizedDelaySec", "Unit"}
PATH = {"PathExists", "PathExistsGlob", "PathChanged", "PathModified", "DirectoryNotEmpty", "Unit", "MakeDirectory", "DirectoryMode"}
MOUNT = {"What", "Where", "Type", "Options", "TimeoutSec", "DirectoryMode"}
SWAP = {"What", "Priority", "Options", "TimeoutSec"}

HANDLED = {
    "Unit": UNIT, "Service": SERVICE | EXEC, "Socket": SOCKET, "Timer": TIMER, "Path": PATH, "Mount": MOUNT | EXEC,
    "Swap": SWAP | EXEC, "Slice": set(CGROUP), "Automount": {"Where"}, "Scope": set(CGROUP),
}

SIGNALS = {n: i for i, n in enumerate(
    "HUP INT QUIT ILL TRAP ABRT BUS FPE KILL USR1 SEGV USR2 PIPE ALRM TERM STKFLT CHLD CONT STOP TSTP TTIN TTOU URG XCPU "
    "XFSZ VTALRM PROF WINCH IO PWR SYS".split(), 1)}

EXIT_CODES = {
    "SUCCESS": 0, "FAILURE": 1, "INVALIDARGUMENT": 2, "NOTIMPLEMENTED": 3, "NOPERMISSION": 4, "NOTINSTALLED": 5,
    "NOTCONFIGURED": 6, "NOTRUNNING": 7, "USAGE": 64, "DATAERR": 65, "NOINPUT": 66, "NOUSER": 67, "NOHOST": 68, "UNAVAILABLE": 69,
    "SOFTWARE": 70, "OSERR": 71, "OSFILE": 72, "CANTCREAT": 73, "IOERR": 74, "TEMPFAIL": 75, "PROTOCOL": 76, "NOPERM": 77, "CONFIG": 78,
}

CAPABILITIES = (
    "CHOWN DAC_OVERRIDE DAC_READ_SEARCH FOWNER FSETID KILL SETGID SETUID SETPCAP LINUX_IMMUTABLE NET_BIND_SERVICE NET_BROADCAST "
    "NET_ADMIN NET_RAW IPC_LOCK IPC_OWNER SYS_MODULE SYS_RAWIO SYS_CHROOT SYS_PTRACE SYS_PACCT SYS_ADMIN SYS_BOOT SYS_NICE "
    "SYS_RESOURCE SYS_TIME SYS_TTY_CONFIG MKNOD LEASE AUDIT_WRITE AUDIT_CONTROL SETFCAP MAC_OVERRIDE MAC_ADMIN SYSLOG WAKE_ALARM "
    "BLOCK_SUSPEND AUDIT_READ PERFMON BPF CHECKPOINT_RESTORE").split()


def signal_number(text):
    name = text.strip().removeprefix("SIG")
    if name.isdigit():
        return int(name)
    if name.startswith("RTMIN"):
        return 34 + int(name[5:] or 0)      # glibc's SIGRTMIN
    if name.startswith("RTMAX"):
        return 64 + int(name[5:] or 0)
    if name not in SIGNALS:
        raise ValueError(f"unknown signal '{text}'")
    return SIGNALS[name]


def classify(section, key):
    """'handled', 'refused', 'hardening', 'degraded', 'note', 'ignored' or 'unknown'."""
    if section.startswith("X-") or key.startswith("X-") or section == "Install":
        return "ignored"
    if section == "Unit" and (key.startswith("Condition") or key.startswith("Assert")):
        return "handled"
    if key in HANDLED.get(section, ()):
        return "handled"
    if key in REFUSED.get(section, ()):
        return "refused"
    for name, table in (("hardening", HARDENING), ("degraded", DEGRADED), ("note", NOTED), ("ignored", IGNORED)):
        if key in table:
            return name
    return "unknown"
