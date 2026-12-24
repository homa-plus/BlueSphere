#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>

#ifdef _WIN32

#include <process.h>
#include <stdint.h>

#define BUILDTOOL_PATH ".\\buildtool.exe"

#else

#include <sys/types.h>
#include <sys/wait.h>
#include <spawn.h>
#include <unistd.h>

extern char** environ;

#define BUILDTOOL_PATH "./buildtool"

#endif


/*
 * Запускает buildtool и ожидает завершения.
 *
 * Возвращает:
 *   0  — запуск выполнен успешно, exit_code содержит код приложения.
 *  -1  — ошибка запуска или ожидания.
 */
static int run_buildtool(char** args, int* exit_code)
{
#ifdef _WIN32

    intptr_t result = _spawnv(
        _P_WAIT,
        BUILDTOOL_PATH,
        (const char* const*)args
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
        BUILDTOOL_PATH,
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

        /*
         * Linux сохраняет только младшие 8 бит exit code.
         *
         * Поэтому коды 7701-7749 соответствуют
         * фактическим кодам завершения 21-69.
         */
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

        child_argv[count++] = (char*)BUILDTOOL_PATH;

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

        if (run_buildtool(child_argv, &exit_code) != 0)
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

    return final_code;
}