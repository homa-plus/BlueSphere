#define _POSIX_C_SOURCE 200809L

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <process.h>
#else
#include <sys/types.h>
#include <sys/wait.h>
#include <spawn.h>
#include <unistd.h>
#include <fcntl.h>
#include <limits.h>
#include <time.h>
#ifdef __APPLE__
#include <mach-o/dyld.h>
#endif
extern char **environ;
#endif

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdint.h>
#include <errno.h>

#ifdef _WIN32
#define BUILDTOOL_NAME "buildtool.exe"
#else
#define BUILDTOOL_NAME "buildtool"
#endif

static char *duplicate_string(const char *value)
{
    size_t length = strlen(value) + 1;
    char *copy = (char *)malloc(length);
    if (copy != NULL)
        memcpy(copy, value, length);
    return copy;
}

static char *get_executable_path(void)
{
#ifdef _WIN32
    size_t capacity = 512;
    for (;;)
    {
        char *buffer = (char *)malloc(capacity);
        if (!buffer)
            return NULL;

        DWORD length = GetModuleFileNameA(NULL, buffer, (DWORD)capacity);
        if (length == 0)
        {
            free(buffer);
            return NULL;
        }
        if ((size_t)length < capacity)
            return buffer;

        free(buffer);
        if (capacity > 1024 * 1024)
            return NULL;
        capacity *= 2;
    }
#elif defined(__APPLE__)
    uint32_t size = 0;
    (void)_NSGetExecutablePath(NULL, &size);
    if (size == 0)
        return NULL;

    char *buffer = (char *)malloc((size_t)size + 1);
    if (!buffer)
        return NULL;
    if (_NSGetExecutablePath(buffer, &size) != 0)
    {
        free(buffer);
        return NULL;
    }

    char resolved[PATH_MAX];
    if (realpath(buffer, resolved) != NULL)
    {
        free(buffer);
        return duplicate_string(resolved);
    }
    return buffer;
#else
    size_t capacity = 512;
    for (;;)
    {
        char *buffer = (char *)malloc(capacity + 1);
        if (!buffer)
            return NULL;

        ssize_t length = readlink("/proc/self/exe", buffer, capacity);
        if (length < 0)
        {
            free(buffer);
            return NULL;
        }
        if ((size_t)length < capacity)
        {
            buffer[length] = '\0';
            return buffer;
        }

        free(buffer);
        if (capacity > 1024 * 1024)
            return NULL;
        capacity *= 2;
    }
#endif
}

static char *get_buildtool_path(void)
{
    char *exe_path = get_executable_path();
    if (!exe_path)
        return NULL;

    char *last_separator = strrchr(exe_path, '/');
#ifdef _WIN32
    char *backslash = strrchr(exe_path, '\\');
    if (!last_separator || (backslash && backslash > last_separator))
        last_separator = backslash;
#endif

    size_t directory_length = last_separator
        ? (size_t)(last_separator - exe_path + 1)
        : 0;
    size_t name_length = strlen(BUILDTOOL_NAME);

    char *result = (char *)malloc(directory_length + name_length + 1);
    if (!result)
    {
        free(exe_path);
        return NULL;
    }

    memcpy(result, exe_path, directory_length);
    memcpy(result + directory_length, BUILDTOOL_NAME, name_length + 1);
    free(exe_path);
    return result;
}

static int set_working_directory_to_executable(void)
{
    char *path = get_executable_path();
    if (!path)
        return -1;

    char *separator = strrchr(path, '/');
#ifdef _WIN32
    char *backslash = strrchr(path, '\\');
    if (!separator || (backslash && backslash > separator))
        separator = backslash;
#endif
    if (!separator)
    {
        free(path);
        return -1;
    }

#ifdef _WIN32
    if (separator == path + 2 && path[1] == ':')
        separator[1] = '\0';
    else
        *separator = '\0';

    int result = SetCurrentDirectoryA(path) ? 0 : -1;
#else
    if (separator == path)
        separator[1] = '\0';
    else
        *separator = '\0';

    int result = chdir(path);
#endif
    free(path);
    return result;
}

static char *create_restart_file(void)
{
#ifdef _WIN32
    char directory[MAX_PATH + 1];
    char temporary[MAX_PATH + 1];
    char script[MAX_PATH + 1];

    DWORD length = GetTempPathA(MAX_PATH, directory);
    if (length == 0 || length > MAX_PATH)
        return NULL;
    if (GetTempFileNameA(directory, "blr", 0, temporary) == 0)
        return NULL;

    strcpy(script, temporary);
    char *extension = strrchr(script, '.');
    if (!extension)
    {
        DeleteFileA(temporary);
        return NULL;
    }
    strcpy(extension, ".cmd");

    if (!MoveFileExA(temporary, script, MOVEFILE_REPLACE_EXISTING))
    {
        DeleteFileA(temporary);
        return NULL;
    }
    return duplicate_string(script);
#else
    const char *directory = getenv("TMPDIR");
    if (!directory || !directory[0] || directory[0] != '/')
        directory = "/tmp";

    size_t length = strlen(directory);
    int needs_separator = directory[length - 1] != '/';
    size_t capacity = length + (size_t)needs_separator + sizeof("blue_restart_XXXXXX");
    char *path = (char *)malloc(capacity);
    if (!path)
        return NULL;

    snprintf(path, capacity, "%s%sblue_restart_XXXXXX",
        directory, needs_separator ? "/" : "");

    int fd = mkstemp(path);
    if (fd < 0)
    {
        free(path);
        return NULL;
    }
    close(fd);
    return path;
#endif
}

static int run_buildtool(const char *path, char **args, int *exit_code)
{
#ifdef _WIN32
    intptr_t result = _spawnv(_P_WAIT, path, (const char * const *)args);
    if (result == -1)
    {
        perror("Failed to start buildtool");
        return -1;
    }
    *exit_code = (int)result;
    return 0;
#else
    pid_t pid;
    int error = posix_spawn(&pid, path, NULL, NULL, args, environ);
    if (error != 0)
    {
        errno = error;
        perror("Failed to start buildtool");
        return -1;
    }

    int status;
    while (waitpid(pid, &status, 0) < 0)
    {
        if (errno == EINTR)
            continue;
        perror("waitpid(buildtool)");
        return -1;
    }

    if (WIFEXITED(status))
        *exit_code = WEXITSTATUS(status);
    else if (WIFSIGNALED(status))
        *exit_code = 128 + WTERMSIG(status);
    else
        *exit_code = 1;
    return 0;
#endif
}

static int run_restart_script(const char *path, int *exit_code)
{
#ifdef _WIN32
    char command_line[32768];
    int written = snprintf(command_line, sizeof(command_line),
        "cmd.exe /D /S /C \"\"%s\"\"", path);
    if (written < 0 || (size_t)written >= sizeof(command_line))
    {
        fprintf(stderr, "Restartutl: command path is too long\n");
        return -1;
    }

    STARTUPINFOA startup;
    PROCESS_INFORMATION process;
    memset(&startup, 0, sizeof(startup));
    memset(&process, 0, sizeof(process));
    startup.cb = sizeof(startup);
    startup.dwFlags = STARTF_USESTDHANDLES;
    startup.hStdInput = GetStdHandle(STD_INPUT_HANDLE);
    startup.hStdOutput = GetStdHandle(STD_OUTPUT_HANDLE);
    startup.hStdError = GetStdHandle(STD_ERROR_HANDLE);

    if (!CreateProcessA(NULL, command_line, NULL, NULL, TRUE, 0,
        NULL, NULL, &startup, &process))
    {
        fprintf(stderr, "Restartutl: failed to start server command (error %lu)\n",
            (unsigned long)GetLastError());
        return -1;
    }

    WaitForSingleObject(process.hProcess, INFINITE);
    DWORD code = 1;
    if (!GetExitCodeProcess(process.hProcess, &code))
    {
        fprintf(stderr, "Restartutl: failed to get server exit code (error %lu)\n",
            (unsigned long)GetLastError());
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
        return -1;
    }

    CloseHandle(process.hThread);
    CloseHandle(process.hProcess);
    *exit_code = (int)code;
    return 0;
#else
    pid_t pid;
    char *const args[] = { (char *)"/bin/sh", (char *)path, NULL };
    int error = posix_spawn(&pid, "/bin/sh", NULL, NULL, args, environ);
    if (error != 0)
    {
        errno = error;
        perror("Restartutl: failed to start server command");
        return -1;
    }

    int status;
    while (waitpid(pid, &status, 0) < 0)
    {
        if (errno == EINTR)
            continue;
        perror("waitpid(server)");
        return -1;
    }

    if (WIFEXITED(status))
        *exit_code = WEXITSTATUS(status);
    else if (WIFSIGNALED(status))
        *exit_code = 128 + WTERMSIG(status);
    else
        *exit_code = 1;
    return 0;
#endif
}

static void wait_before_restart(void)
{
#ifdef _WIN32
    Sleep(2000);
#else
    struct timespec delay;
    delay.tv_sec = 2;
    delay.tv_nsec = 0;
    while (nanosleep(&delay, &delay) < 0 && errno == EINTR)
        ;
#endif
}

static int is_restart_option(const char *argument, int *enabled)
{
    const char *value = NULL;
    if (strcmp(argument, "-restart") == 0 ||
        strcmp(argument, "--restart") == 0 ||
        strcmp(argument, "-wake-up") == 0)
    {
        *enabled = 1;
        return 1;
    }

    if (strncmp(argument, "-restart=", 9) == 0)
        value = argument + 9;
    else if (strncmp(argument, "--restart=", 10) == 0)
        value = argument + 10;

    if (value)
    {
        *enabled = strcmp(value, "0") != 0 &&
            strcmp(value, "false") != 0 &&
            strcmp(value, "no") != 0;
        return 1;
    }
    return 0;
}

static int should_skip_buildtool_argument(const char *argument)
{
    return strcmp(argument, "-") == 0 ||
        strcmp(argument, "-restart") == 0 ||
        strcmp(argument, "--restart") == 0 ||
        strcmp(argument, "-wake-up") == 0 ||
        strncmp(argument, "-restart=", 9) == 0 ||
        strncmp(argument, "--restart=", 10) == 0;
}

static int file_exists(const char *path)
{
#ifdef _WIN32
    DWORD attributes = GetFileAttributesA(path);
    return attributes != INVALID_FILE_ATTRIBUTES &&
        (attributes & FILE_ATTRIBUTE_DIRECTORY) == 0;
#else
    return access(path, F_OK) == 0;
#endif
}

static int get_log_level(int argc, char **argv)
{
    int level = 0;
    for (int i = 1; i < argc; ++i)
    {
        if (strcmp(argv[i], "-log-lvl") == 0 && i + 1 < argc)
            level = atoi(argv[++i]);
        else if (strncmp(argv[i], "-log-lvl=", 9) == 0)
            level = atoi(argv[i] + 9);
    }
    return level;
}

int main(int argc, char **argv)
{
    int restart_on_failure = 0;
    int log_level = get_log_level(argc, argv);
    for (int i = 1; i < argc; ++i)
        (void)is_restart_option(argv[i], &restart_on_failure);

    if (set_working_directory_to_executable() != 0)
    {
#ifdef _WIN32
        fprintf(stderr, "Restartutl: failed to set working directory (error %lu)\n",
            (unsigned long)GetLastError());
#else
        perror("Restartutl: failed to set working directory");
#endif
        return 1;
    }

    char *buildtool_path = get_buildtool_path();
    if (!buildtool_path)
    {
        fprintf(stderr, "Restartutl: failed to locate buildtool next to the executable\n");
        return 1;
    }

    char *restart_file = create_restart_file();
    if (!restart_file)
    {
        fprintf(stderr, "Restartutl: failed to create temporary handoff file\n");
        free(buildtool_path);
        return 1;
    }

    /* Internal supervisor arguments are owned by Restartutl. The rest of the
       user's arguments are forwarded unchanged, except the standalone "-". */
    char **child_argv = (char **)calloc((size_t)argc + 6, sizeof(char *));
    if (!child_argv)
    {
        perror("calloc");
        remove(restart_file);
        free(restart_file);
        free(buildtool_path);
        return 1;
    }

    size_t count = 0;
    child_argv[count++] = buildtool_path;
    child_argv[count++] = "-blu";
    child_argv[count++] = "0";
    child_argv[count++] = "-restart-file";
    child_argv[count++] = restart_file;

    for (int i = 1; i < argc; ++i)
    {
        if (should_skip_buildtool_argument(argv[i]))
            continue;

        /* Restartutl owns these internal options and replaces their values. */
        if (strcmp(argv[i], "-blu") == 0 ||
            strcmp(argv[i], "-restart-file") == 0)
        {
            if (i + 1 < argc)
                ++i;
            continue;
        }
        if (strncmp(argv[i], "-blu=", 5) == 0 ||
            strncmp(argv[i], "-restart-file=", 14) == 0)
            continue;

        child_argv[count++] = argv[i];
    }
    child_argv[count] = NULL;

    int final_code = 0;
    int build_code = 0;
    remove(restart_file);

    if (run_buildtool(buildtool_path, child_argv, &build_code) != 0)
    {
        final_code = 127;
        goto cleanup;
    }
    if (build_code != 0)
    {
        final_code = build_code;
        goto cleanup;
    }

    /* -no-run (or a help-only invocation) intentionally creates no handoff. */
    if (!file_exists(restart_file))
        goto cleanup;

    for (;;)
    {
        int server_code = 0;
        if (run_restart_script(restart_file, &server_code) != 0)
        {
            final_code = 127;
            break;
        }

        if (server_code == 0 || !restart_on_failure)
        {
            final_code = server_code;
            break;
        }

        if (log_level >= 0)
            fprintf(stderr,
                "Restartutl: server exited with code %d; restarting in 2 seconds.\n",
                server_code);
        wait_before_restart();
    }

cleanup:
    free(child_argv);
    remove(restart_file);
    free(restart_file);
    free(buildtool_path);
    return final_code;
}