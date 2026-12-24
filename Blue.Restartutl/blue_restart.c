#ifdef _WIN32
    #include <windows.h>
    #include <process.h>
#else
    #include <sys/types.h>
    #include <sys/wait.h>
    #include <spawn.h>
    #include <unistd.h>

    extern char **environ;
#endif

#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>

#ifdef _WIN32
    #define BUILDTOOL_NAME "buildtool.exe"
#else
    #define BUILDTOOL_NAME "buildtool"
#endif


static char *get_executable_path(void)
{
    size_t capacity = 512;

    for (;;)
    {
        char *buffer = malloc(capacity);

        if (!buffer)
            return NULL;

#ifdef _WIN32

        DWORD length = GetModuleFileNameA(
            NULL,
            buffer,
            (DWORD)capacity
        );

        if (length == 0)
        {
            free(buffer);
            return NULL;
        }

        if ((size_t)length < capacity - 1)
            return buffer;

#else

        ssize_t length = readlink(
            "/proc/self/exe",
            buffer,
            capacity
        );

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

#endif

        free(buffer);

        if (capacity > 1024 * 1024)
            return NULL;

        capacity *= 2;
    }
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

    char *result = malloc(directory_length + name_length + 1);

    if (!result)
    {
        free(exe_path);
        return NULL;
    }

    memcpy(result, exe_path, directory_length);

    memcpy(
        result + directory_length,
        BUILDTOOL_NAME,
        name_length + 1
    );

    free(exe_path);

    return result;
}


static int run_buildtool(
    const char *buildtool_path,
    char **args,
    int *exit_code
)
{
#ifdef _WIN32

    intptr_t result = _spawnv(
        _P_WAIT,
        buildtool_path,
        (const char * const *)args
    );

    if (result == -1)
    {
        perror("Failed to start buildtool");
        return -1;
    }

    *exit_code = (int)result;
    return 0;

#else

    pid_t pid;

    int error = posix_spawn(
        &pid,
        buildtool_path,
        NULL,
        NULL,
        args,
        environ
    );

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

        perror("waitpid");
        return -1;
    }

    if (WIFEXITED(status))
    {
        int code = WEXITSTATUS(status);

        if (code >= 21 && code <= 69)
            code = 7700 + (code - 20);

        *exit_code = code;
    }
    else if (WIFSIGNALED(status))
    {
        *exit_code = 128 + WTERMSIG(status);
    }
    else
    {
        *exit_code = 1;
    }

    return 0;

#endif
}


int main(int argc, char** argv)
{
    char *buildtool_path = get_buildtool_path();

    if (!buildtool_path)
    {
        fprintf(stderr, "Failed to locate launcher directory\n");
        return 1;
    }


    int wake_up = 0;

    /*
     * Проверяем наличие -wake-up.
     * Сам аргумент при этом тоже передаётся buildtool.
     */
    for (int i = 1; i < argc; i++)
    {
        if (strcmp(argv[i], "-wake-up") == 0)
        {
            wake_up = 1;
            break;
        }
    }

    /*
     * Максимальный размер:
     *
     * argv[0]
     * -blu
     * 0
     * пользовательские аргументы
     * -blu
     * N
     * NULL
     */
    char** child_argv = calloc(
        (size_t)argc + 5,
        sizeof(char*)
    );

    if (child_argv == NULL)
    {
        perror("calloc");
        return 1;
    }

    /*
     * Дополнительный параметр -blu при повторном запуске.
     * 0 означает отсутствие дополнительного кода ошибки.
     */
    int retry_code = 0;

    int final_code = 0;

    for (;;)
    {
        size_t count = 0;

        char retry_text[16];

        child_argv[count++] = buildtool_path;

        /*
         * Базовые аргументы передаются при каждом запуске.
         */
        child_argv[count++] = "-blu";
        child_argv[count++] = "0";

        /*
         * Передаём исходные аргументы,
         * исключая аргумент "-".
         */
        for (int i = 1; i < argc; i++)
        {
            if (strcmp(argv[i], "-") == 0)
                continue;

            child_argv[count++] = argv[i];
        }

        /*
         * При специальном коде ошибки
         * добавляем -blu N в конец аргументов.
         */
        if (retry_code > 0)
        {
            snprintf(
                retry_text,
                sizeof(retry_text),
                "%d",
                retry_code
            );

            child_argv[count++] = "-blu";
            child_argv[count++] = retry_text;
        }

        child_argv[count] = NULL;

        int exit_code;

        if (run_buildtool(buildtool_path, child_argv, &exit_code) != 0)
        {
            final_code = 127;
            break;
        }

        /*
         * Успешное завершение.
         */
        if (exit_code == 0)
        {
            final_code = 0;
            break;
        }

        /*
         * Специальные коды 7701-7749.
         */
        if (exit_code >= 7701 && exit_code <= 7749)
        {
            retry_code = exit_code - 7700;

            continue;
        }

        /*
         * -wake-up:
         * повторяем запуск при любом ненулевом коде.
         */
        if (wake_up)
        {
            retry_code = 0;

            continue;
        }

        /*
         * Обычная ошибка — завершаемся
         * с кодом buildtool.
         */
        final_code = exit_code;
        break;
    }

    free(child_argv);
    free(buildtool_path);

    return final_code;
}