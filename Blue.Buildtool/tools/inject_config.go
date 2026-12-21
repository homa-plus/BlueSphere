package main

import (
	"buildtool/selfdata"
	"flag"
	"fmt"
	"io"
	"os"
	"path/filepath"
)

func main() {
	source := flag.String("src", "", "Source executable")
	data := flag.String("data", "", "File with data to append")
	output := flag.String("out", "", "Output executable")

	flag.Parse()

	if *source == "" || *data == "" || *output == "" {
		flag.Usage()
		os.Exit(1)
	}

	if err := build(*source, *data, *output); err != nil {
		fmt.Fprintln(os.Stderr, "Build failed:", err)
		os.Exit(1)
	}
}

func build(source, dataPath, output string) error {
	// Проверяем исходный EXE.
	srcInfo, err := os.Stat(source)
	if err != nil {
		return fmt.Errorf("source executable: %w", err)
	}

	if !srcInfo.Mode().IsRegular() {
		return fmt.Errorf("source is not a regular file")
	}

	// Читаем исходные данные.
	data, err := os.ReadFile(dataPath)
	if err != nil {
		return fmt.Errorf("read data: %w", err)
	}

	// Открываем исходный EXE.
	src, err := os.Open(source)
	if err != nil {
		return err
	}
	defer src.Close()

	// Создаём выходной файл.
	dst, err := os.Create(output)
	if err != nil {
		return err
	}

	// Копируем EXE.
	_, copyErr := io.Copy(dst, src)
	closeErr := dst.Close()

	if copyErr != nil {
		os.Remove(output)
		return fmt.Errorf("copy executable: %w", copyErr)
	}
	if closeErr != nil {
		os.Remove(output)
		return closeErr
	}

	// Дописываем сжатые данные.
	if err := selfdata.AppendData(output, data); err != nil {
		os.Remove(output)
		return fmt.Errorf("append data: %w", err)
	}

	// Итоговая информация.
	outInfo, err := os.Stat(output)
	if err != nil {
		return err
	}

	fmt.Println("Build completed!")
	fmt.Println("Source:     ", filepath.Base(source))
	fmt.Println("Data size:  ", len(data), "bytes")
	fmt.Println("Output:     ", output)
	fmt.Println("Final size: ", outInfo.Size(), "bytes")

	return nil
}
